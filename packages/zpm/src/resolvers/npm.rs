use std::{collections::BTreeMap, str::FromStr, sync::LazyLock};

use chrono::{DateTime, Utc};
use regex::Regex;
use serde::Deserialize;
use serde_with::{serde_as, DefaultOnError, MapSkipError};
use zpm_config::NpmTrustPolicy;
use zpm_parsers::{JsonDocument, RawJsonValue};
use zpm_primitives::{AnonymousSemverRange, Descriptor, Ident, Locator, Range, Reference, RegistryReference, RegistrySemverRange, RegistryTagRange};
use zpm_utils::UrlEncoded;

use crate::{
    error::Error,
    http_npm,
    install::{InstallContext, InstallOpResult, IntoResolutionResult, ResolutionResult},
    manifest::RemoteManifest,
    npm::{self, TrustDowngrade, TrustEvidence, TrustHistory},
    resolvers::{Resolution, workspace},
};

static NODE_GYP_IDENT: LazyLock<Ident> = LazyLock::new(|| Ident::from_str("node-gyp").unwrap());
static NODE_GYP_MATCH: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"\b(node-gyp|prebuild-install)\b").unwrap());

static INSTALL_SCRIPTS: &[&str] = &["preinstall", "install", "postinstall"];

/**
 * We need to read the scripts to figure out whether the package has an implicit node-gyp dependency.
 */
#[serde_as]
#[derive(Clone, Deserialize, Debug)]
struct RemoteManifestWithScripts {
    #[serde(flatten)]
    remote: RemoteManifest,

    #[serde(default)]
    #[serde_as(deserialize_as = "DefaultOnError")]
    gypfile: Option<bool>,

    #[serde(default)]
    #[serde(skip_serializing_if = "BTreeMap::is_empty")]
    scripts: BTreeMap<String, String>,
}

fn fix_manifest(manifest: &mut RemoteManifestWithScripts) {
    // Manually add node-gyp dependency if there is a script using it and not already set
    // This is because the npm registry will automatically add a `node-gyp rebuild` install script
    // in the metadata if there is not already an install script and a binding.gyp file exists.
    // Also, node-gyp is not always set as a dependency in packages, so it will also be added if used in scripts.
    //
    // Packages setting `gypfile` to `false` explicitly opt out of being built with node-gyp (they
    // typically ship prebuilt binaries); for them only the install scripts we'd actually run can
    // need node-gyp, not the development scripts (`build-release`, ...) that happen to mention it.
    //
    if !manifest.remote.dependencies.contains_key(&NODE_GYP_IDENT) && !manifest.remote.peer_dependencies.contains_key(&NODE_GYP_IDENT) {
        let opts_out_of_gyp
            = manifest.gypfile == Some(false);

        for (name, script) in &manifest.scripts {
            if opts_out_of_gyp && !INSTALL_SCRIPTS.contains(&name.as_str()) {
                continue;
            }

            if NODE_GYP_MATCH.is_match(script.as_str()) {
                manifest.remote.dependencies.insert(NODE_GYP_IDENT.clone(), Descriptor::new_semver(NODE_GYP_IDENT.clone(), "*").unwrap());
                break;
            }
        }
    }
}

fn registry_reference_for_manifest(
    config: &zpm_config::Configuration,
    package_ident: &Ident,
    version: &zpm_semver::Version,
    manifest: &RemoteManifestWithScripts,
) -> Result<RegistryReference, Error> {
    let dist_manifest = manifest.remote.dist
        .as_ref()
        .expect("Expected the registry to return a 'dist' field amongst the manifest data");

    let registry_base
        = http_npm::get_registry_for_ident(config, Some(package_ident), false)?;

    let url = if npm::is_conventional_tarball_url(&registry_base, &package_ident, version, dist_manifest.tarball.clone()) {
        None
    } else {
        Some(UrlEncoded::new(dist_manifest.tarball.clone()))
    };

    Ok(RegistryReference {
        ident: package_ident.clone(),
        version: version.clone(),
        url,
    })
}

fn build_resolution_result(context: &InstallContext, descriptor: &Descriptor, package_ident: &Ident, version: zpm_semver::Version, mut manifest: RemoteManifestWithScripts) -> Result<ResolutionResult, Error> {
    let project = context.project
        .expect("The project is required for resolving a workspace package");

    fix_manifest(&mut manifest);

    let registry_reference
        = registry_reference_for_manifest(&project.config, package_ident, &version, &manifest)?;

    let locator
        = descriptor.resolve_with(registry_reference.into());

    Resolution::from_remote_manifest(locator, manifest.remote)
        .into_resolution_result(context)
}

async fn load_manifest_from_full_metadata(
    context: &InstallContext<'_>,
    registry_base: &str,
    authorization: Option<&str>,
    params: &RegistryReference,
) -> Result<RemoteManifestWithScripts, Error> {
    let project = context.project
        .expect("The project is required for resolving a workspace package");

    let bytes
        = http_npm::get_package_metadata(&http_npm::GetPackageMetadataParams {
            http_client: &project.http_client,
            registry: registry_base,
            ident: &params.ident,
            authorization,
            global_folder: &project.config.settings.global_folder.value,
            refresh_lockfile: context.refresh_lockfile,
            trust_evidence: http_npm::needs_trust_evidence(&project.config, registry_base, &params.ident),
            background_writes: context.background_writes.as_deref(),
        }).await?;

    #[derive(Deserialize)]
    struct RegistryMetadata<'a> {
        #[serde(borrow, deserialize_with = "npm::deserialize_packument_versions")]
        versions: BTreeMap<zpm_semver::Version, RawJsonValue<'a>>,
    }

    let registry_data: RegistryMetadata<'_>
        = JsonDocument::hydrate_from_slice(&bytes[..])?;

    let manifest
        = registry_data.versions.get(&params.version)
            .ok_or_else(|| Error::NoCandidatesFound(AnonymousSemverRange {range: zpm_semver::Range::exact(params.version.clone())}.into()))?;

    Ok(JsonDocument::hydrate_from_value(manifest)?)
}

pub async fn resolve_semver_or_workspace_descriptor(context: &InstallContext<'_>, descriptor: &Descriptor, params: &RegistrySemverRange) -> Result<ResolutionResult, Error> {
    let project = context.project
        .expect("The project is required for resolving a workspace package");

    if project.config.settings.enable_transparent_workspaces.value {
        if let Some(resolved) = workspace::resolve_ident(context, &descriptor.ident) {
            if params.range.check(&resolved.resolution.version) {
                return Ok(resolved);
            }
        }
    }

    resolve_semver_descriptor(context, descriptor, params).await
}

/// Applies `npmMinimalAgeGate` to the versions of a package, and remembers
/// the newest one it rejected: when the gate is what leaves a resolution
/// without candidate, that's the version the user has to be told about.
struct AgeGate<'a> {
    context: &'a InstallContext<'a>,
    ident: &'a Ident,
    minimal_age: std::time::Duration,
    release_times: Option<&'a BTreeMap<zpm_semver::Version, DateTime<Utc>>>,
    newest_rejected: Option<(zpm_semver::Version, DateTime<Utc>)>,
}

impl<'a> AgeGate<'a> {
    fn new(context: &'a InstallContext<'a>, ident: &'a Ident, minimal_age: std::time::Duration, release_times: Option<&'a BTreeMap<zpm_semver::Version, DateTime<Utc>>>) -> Self {
        AgeGate {
            context,
            ident,
            minimal_age,
            release_times,
            newest_rejected: None,
        }
    }

    fn approves(&mut self, version: &zpm_semver::Version) -> bool {
        if self.minimal_age.is_zero() {
            return true;
        }

        // Registries that don't tell when a version was released (GitHub
        // Packages) can't be gated
        let Some(released) = self.release_times.and_then(|map| map.get(version)) else {
            return true;
        };

        if self.context.install_time >= *released + self.minimal_age {
            return true;
        }

        if is_preapproved(self.context, self.ident, version) {
            return true;
        }

        if self.newest_rejected.as_ref().is_none_or(|(newest, _)| newest < version) {
            self.newest_rejected = Some((version.clone(), *released));
        }

        false
    }

    /// The error to report when no candidate was found for the range, if
    /// the gate rejected some. `trust_downgrade` is set when the trust policy
    /// rejects the version as well.
    fn into_error(self, range: &Range, trust_downgrade: Option<TrustDowngrade>) -> Option<Error> {
        self.newest_rejected.map(|(version, released)| Error::NoCandidatesOldEnough {
            range: range.clone(),
            ident: self.ident.clone(),
            version,
            released,
            minimal_age: self.minimal_age,
            trust_downgrade: trust_downgrade.map(Box::new),
        })
    }
}

/// Applies `npmTrustPolicy` to the versions of a package: with `no-downgrade`,
/// a version is rejected if a version published before it had stronger trust
/// evidence (see `TrustEvidence`). Like `AgeGate`, it remembers the newest
/// version it rejected, to tell the user about it.
struct TrustGate<'a> {
    context: &'a InstallContext<'a>,
    ident: &'a Ident,
    policy: NpmTrustPolicy,
    release_times: Option<&'a BTreeMap<zpm_semver::Version, DateTime<Utc>>>,
    versions: &'a BTreeMap<zpm_semver::Version, RawJsonValue<'a>>,
    history: Option<TrustHistory>,
    newest_rejected: Option<TrustDowngrade>,
}

impl<'a> TrustGate<'a> {
    fn new(context: &'a InstallContext<'a>, ident: &'a Ident, policy: NpmTrustPolicy, release_times: Option<&'a BTreeMap<zpm_semver::Version, DateTime<Utc>>>, versions: &'a BTreeMap<zpm_semver::Version, RawJsonValue<'a>>) -> Self {
        TrustGate {
            context,
            ident,
            policy,
            release_times,
            versions,
            history: None,
            newest_rejected: None,
        }
    }

    fn approves(&mut self, version: &zpm_semver::Version) -> bool {
        let Some(downgrade) = self.downgrade(version) else {
            return true;
        };

        if self.newest_rejected.as_ref().is_none_or(|newest| newest.version < *version) {
            self.newest_rejected = Some(downgrade);
        }

        false
    }

    /// The downgrade the policy rejects the version for, if it does; unlike
    /// `approves`, the version isn't recorded as rejected.
    fn downgrade(&mut self, version: &zpm_semver::Version) -> Option<TrustDowngrade> {
        if self.policy == NpmTrustPolicy::Off {
            return None;
        }

        // Registries that don't tell when versions were released (GitHub
        // Packages) don't tell which ones came first either; as with the age
        // gate, their packages can't be checked
        let release_times
            = self.release_times?;
        let released
            = release_times.get(version)?;
        let manifest
            = self.versions.get(version)?;

        let project = self.context.project
            .expect("The project is required for resolving a workspace package");

        if let Some(ignore_after) = project.config.settings.npm_trust_policy_ignore_after.value {
            if self.context.install_time > *released + ignore_after {
                return None;
            }
        }

        // Only computed once a version needs to be checked, since it
        // requires reading the evidence of all the versions
        let versions
            = self.versions;
        let history = self.history.get_or_insert_with(|| {
            TrustHistory::new(versions.iter().filter_map(|(version, manifest)| {
                release_times.get(version).map(|released| (version.clone(), *released, TrustEvidence::from_packument_version(manifest)))
            }))
        });

        let (earlier_evidence, earlier_version)
            = history.strongest_before(released, version.rc.is_some())?;

        let evidence
            = TrustEvidence::from_packument_version(manifest);

        if evidence >= earlier_evidence {
            return None;
        }

        if is_preapproved(self.context, self.ident, version) {
            return None;
        }

        Some(TrustDowngrade {
            version: version.clone(),
            evidence,
            earlier_version: earlier_version.clone(),
            earlier_evidence,
        })
    }

    /// The error to report when no candidate was found for the range, if
    /// the gate rejected some.
    fn into_error(self, range: &Range) -> Option<Error> {
        self.newest_rejected.map(|downgrade| Error::NoCandidatesTrustedEnough {
            range: range.clone(),
            ident: self.ident.clone(),
            version: downgrade.version,
            evidence: downgrade.evidence,
            earlier_version: downgrade.earlier_version,
            earlier_evidence: downgrade.earlier_evidence,
        })
    }
}

/// Whether the version matches `npmPreapprovedPackages`, which lets it
/// bypass both `npmMinimalAgeGate` and `npmTrustPolicy`.
fn is_preapproved(context: &InstallContext<'_>, ident: &Ident, version: &zpm_semver::Version) -> bool {
    let project = context.project
        .expect("The project is required for resolving a workspace package");

    project.config.settings.npm_preapproved_packages.iter()
        .any(|setting| setting.value.check(ident, version))
}

/// The error to report when no candidate was found for the range, if the
/// gates rejected some: the one about the newest version they rejected (the
/// age gate is checked first, so it's the one reporting the versions both
/// reject, telling that the trust policy rejects them as well).
fn rejected_candidates_error(age_gate: AgeGate<'_>, mut trust_gate: TrustGate<'_>, range: &Range) -> Option<Error> {
    let newest_age_rejection
        = age_gate.newest_rejected.as_ref().map(|(version, _)| version);
    let newest_trust_rejection
        = trust_gate.newest_rejected.as_ref().map(|downgrade| &downgrade.version);

    // The trust policy only checks the versions the age gate approves, so the
    // age gate approved this one: only the trust policy has to be bypassed
    if newest_trust_rejection > newest_age_rejection {
        return trust_gate.into_error(range);
    }

    // The trust policy never checked this one; if it rejects it as well, the
    // error must tell, since bypassing the age gate wouldn't be enough
    let trust_downgrade
        = newest_age_rejection.and_then(|version| trust_gate.downgrade(version));

    age_gate.into_error(range, trust_downgrade)
}

pub fn resolve_aliased(descriptor: &Descriptor, dependencies: Vec<InstallOpResult>) -> Result<ResolutionResult, Error> {
    // When the inner resolution returns Pinned (e.g., during lockfile migration),
    // the graph will add a Refresh dependency that produces Resolved.
    // We need to find the first Resolved result in the dependencies.
    let mut inner_resolution = dependencies.iter()
        .find_map(|dep| match dep {
            InstallOpResult::Resolved(res) => Some(res.clone()),
            _ => None,
        })
        .unwrap_or_else(|| panic!("Expected at least one Resolved result in dependencies for aliased package; got {:?}", dependencies));

    let inner_reference
        = inner_resolution.resolution.locator.reference.clone();

    let new_reference = match inner_reference {
        Reference::Shorthand(inner_params) => RegistryReference {
            ident: inner_resolution.resolution.locator.ident.clone(),
            version: inner_params.version.clone(),
            url: None,
        }.into(),

        Reference::Registry(inner_params) => RegistryReference {
            ident: inner_params.ident.clone(),
            version: inner_params.version.clone(),
            url: inner_params.url.clone(),
        }.into(),

        // For non-conventional tarball URLs, preserve the URL reference as-is
        // (kept for backwards compatibility with old lockfiles)
        Reference::Url(_) => inner_reference,

        _ => unreachable!("Unexpected reference type in resolve_aliased: {:?}", inner_reference),
    };

    inner_resolution.resolution.locator
        = Locator::new(descriptor.ident.clone(), new_reference);

    Ok(inner_resolution)
}

pub async fn resolve_semver_descriptor(context: &InstallContext<'_>, descriptor: &Descriptor, params: &RegistrySemverRange) -> Result<ResolutionResult, Error> {
    let project = context.project
        .expect("The project is required for resolving a workspace package");

    let package_ident = params.ident.as_ref()
        .unwrap_or(&descriptor.ident);

    let registry_base
        = http_npm::get_registry_for_ident(&project.config, Some(package_ident), false)?;
    let minimal_age_gate
        = http_npm::get_minimal_age_gate(&project.config, registry_base, package_ident);
    let trust_policy
        = http_npm::get_trust_policy(&project.config, registry_base, package_ident);

    let authorization
        = http_npm::get_authorization(&http_npm::GetAuthorizationOptions {
            configuration: &project.config,
            http_client: &project.http_client,
            registry: &registry_base,
            ident: Some(package_ident),
            auth_mode: http_npm::AuthorizationMode::RespectConfiguration,
            allow_oidc: false,
        }).await?;

    let metadata_params = http_npm::GetPackageMetadataParams {
        http_client: &project.http_client,
        registry: &registry_base,
        ident: package_ident,
        authorization: authorization.as_deref(),
        global_folder: &project.config.settings.global_folder.value,
        refresh_lockfile: context.refresh_lockfile,
        trust_evidence: trust_policy != NpmTrustPolicy::Off,
        background_writes: context.background_writes.as_deref(),
    };

    // The versions published since the metadata was fetched are too young
    // for the age gate as long as the metadata itself is: the metadata then
    // resolves the range as an up-to-date one would, and we don't need to
    // ask the registry whether it changed. Preapproved versions skip the
    // gate, so this doesn't apply to the packages they belong to. The trust
    // policy compares each version to the ones released before it, which
    // the versions published since can't change.
    let has_preapproved_versions
        = project.config.settings.npm_preapproved_packages.iter()
            .any(|setting| setting.value.ident().check(package_ident));

    if !has_preapproved_versions {
        if let Some(bytes) = http_npm::get_recent_package_metadata(&metadata_params, minimal_age_gate, context.install_time) {
            if let Ok(Some(result)) = resolve_semver_from_metadata(context, descriptor, params, package_ident, minimal_age_gate, trust_policy, &bytes, true) {
                return Ok(result);
            }
        }
    }

    let bytes
        = http_npm::get_package_metadata(&metadata_params).await?;

    resolve_semver_from_metadata(context, descriptor, params, package_ident, minimal_age_gate, trust_policy, &bytes, false)?
        .ok_or_else(|| Error::NoCandidatesFound(descriptor.range.clone()))
}

/// Resolves a semver range from the metadata of a package. When the
/// metadata comes from the cache without the registry having been asked
/// whether it changed (`is_unverified`), only the resolutions that up-to-date
/// metadata would give as well are returned; `None` means that the registry
/// needs to be asked.
fn resolve_semver_from_metadata(context: &InstallContext<'_>, descriptor: &Descriptor, params: &RegistrySemverRange, package_ident: &Ident, minimal_age_gate: std::time::Duration, trust_policy: NpmTrustPolicy, bytes: &[u8], is_unverified: bool) -> Result<Option<ResolutionResult>, Error> {
    #[serde_as]
    #[derive(Deserialize)]
    struct RegistryMetadata<'a> {
        #[serde_as(as = "Option<MapSkipError<npm::PackumentVersion, _>>")]
        time: Option<BTreeMap<zpm_semver::Version, DateTime<Utc>>>,
        #[serde(borrow, deserialize_with = "npm::deserialize_packument_versions")]
        versions: BTreeMap<zpm_semver::Version, RawJsonValue<'a>>,
    }

    let registry_data: RegistryMetadata
        = JsonDocument::hydrate_from_slice(bytes)?;

    // The age gate lets through the versions it doesn't know the release
    // date of (on registries that don't tell, like GitHub Packages); the
    // versions published since the metadata was fetched would be some
    if is_unverified && registry_data.time.as_ref().is_none_or(|time| time.is_empty()) {
        return Ok(None);
    }

    let mut age_gate
        = AgeGate::new(context, package_ident, minimal_age_gate, registry_data.time.as_ref());
    let mut trust_gate
        = TrustGate::new(context, package_ident, trust_policy, registry_data.time.as_ref(), &registry_data.versions);

    // Iterate in reverse order as we assume that users will most likely use newer versions.
    let mut in_range = registry_data.versions.iter().rev()
        .filter(|(version, _)| params.range.check(version))
        .peekable();

    let candidate = match in_range.peek() {
        Some(_) => in_range.find(|(version, _)| age_gate.approves(version) && trust_gate.approves(version)),

        // The `*` range never matches a prerelease, so a package whose only
        // published versions are prereleases wouldn't be installable at all;
        // when nothing matched we thus retry while tolerating them. We keep
        // this scoped to `*` so that the semantics of other ranges are left
        // untouched.
        None if params.range.is_wildcard() => registry_data.versions.iter().rev()
            .find(|(version, _)| params.range.check_ignore_rc(*version) && age_gate.approves(version) && trust_gate.approves(version)),

        None => None,
    };

    if let Some((version, manifest)) = candidate {
        let manifest
            = JsonDocument::hydrate_from_value(manifest)?;

        return build_resolution_result(context, descriptor, package_ident, version.clone(), manifest)
            .map(Some);
    }

    // The errors are reported from up-to-date metadata only, as it may have
    // the versions they're about
    if is_unverified {
        return Ok(None);
    }

    if let Some(error) = npm::find_ignored_version_error(package_ident, bytes, params.range.source.as_str()) {
        return Err(error);
    }

    if let Some(error) = rejected_candidates_error(age_gate, trust_gate, &descriptor.range) {
        return Err(error);
    }

    Err(Error::NoCandidatesFound(descriptor.range.clone()))
}

pub async fn resolve_tag_descriptor(context: &InstallContext<'_>, descriptor: &Descriptor, params: &RegistryTagRange) -> Result<ResolutionResult, Error> {
    let project = context.project
        .expect("The project is required for resolving a workspace package");

    let package_ident = params.ident.as_ref()
        .unwrap_or(&descriptor.ident);

    let registry_base
        = http_npm::get_registry_for_ident(&project.config, Some(package_ident), false)?;
    let minimal_age_gate
        = http_npm::get_minimal_age_gate(&project.config, registry_base, package_ident);
    let trust_policy
        = http_npm::get_trust_policy(&project.config, registry_base, package_ident);

    let authorization
        = http_npm::get_authorization(&http_npm::GetAuthorizationOptions {
            configuration: &project.config,
            http_client: &project.http_client,
            registry: &registry_base,
            ident: Some(package_ident),
            auth_mode: http_npm::AuthorizationMode::RespectConfiguration,
            allow_oidc: false,
        }).await?;

    let bytes
        = http_npm::get_package_metadata(&http_npm::GetPackageMetadataParams {
            http_client: &project.http_client,
            registry: &registry_base,
            ident: package_ident,
            authorization: authorization.as_deref(),
            global_folder: &project.config.settings.global_folder.value,
            refresh_lockfile: context.refresh_lockfile,
            trust_evidence: trust_policy != NpmTrustPolicy::Off,
            background_writes: context.background_writes.as_deref(),
        }).await?;

    #[serde_as]
    #[derive(Deserialize)]
    struct RegistryMetadata<'a> {
        #[serde(rename(deserialize = "dist-tags"))]
        dist_tags: BTreeMap<String, String>,
        #[serde_as(as = "Option<MapSkipError<npm::PackumentVersion, _>>")]
        time: Option<BTreeMap<zpm_semver::Version, DateTime<Utc>>>,
        #[serde(borrow, deserialize_with = "npm::deserialize_packument_versions")]
        versions: BTreeMap<zpm_semver::Version, RawJsonValue<'a>>,
    }

    // Added lifetime bound to fix 'lifetime may not live long enough'
    let registry_data: RegistryMetadata<'_>
        = JsonDocument::hydrate_from_slice(&bytes[..])?;

    let latest_version = match npm::get_dist_tag_version(package_ident, &registry_data.dist_tags, params.tag.as_str()) {
        Err(Error::TagNotFound(tag)) => {
            return Err(npm::find_ignored_version_error(package_ident, &bytes[..], &tag).unwrap_or(Error::TagNotFound(tag)));
        },

        result => result?,
    };

    let mut age_gate
        = AgeGate::new(context, package_ident, minimal_age_gate, registry_data.time.as_ref());
    let mut trust_gate
        = TrustGate::new(context, package_ident, trust_policy, registry_data.time.as_ref(), &registry_data.versions);

    let metadata_url
        = url::Url::parse(&format!("{}{}", registry_base, npm::registry_url_for_all_versions(package_ident)))?;
    let is_offline
        = !project.http_client.config.is_network_enabled(&metadata_url);

    for (version, manifest) in registry_data.versions.iter().rev() {
        if *version > latest_version {
            continue;
        }

        if version.rc.is_some() && latest_version.rc.is_none() {
            continue;
        }

        if !age_gate.approves(version) || !trust_gate.approves(version) {
            continue;
        }

        let manifest
            = JsonDocument::hydrate_from_value(manifest)?;

        if is_offline {
            let Some(package_cache) = context.package_cache else {
                continue;
            };

            let registry_reference
                = registry_reference_for_manifest(&project.config, package_ident, version, &manifest)?;
            let locator
                = descriptor.resolve_with(registry_reference.into());

            if !package_cache.has_cache_entry(locator, ".zip")? {
                continue;
            }
        }

        return build_resolution_result(context, descriptor, package_ident, version.clone(), manifest);
    }

    // Offline, the versions missing from the cache were skipped as well
    if !is_offline {
        if let Some(error) = rejected_candidates_error(age_gate, trust_gate, &descriptor.range) {
            return Err(error);
        }
    }

    Err(Error::NoCandidatesFound(AnonymousSemverRange {range: zpm_semver::Range::lte(latest_version.clone())}.into()))
}

pub async fn resolve_locator(context: &InstallContext<'_>, locator: &Locator, params: &RegistryReference) -> Result<ResolutionResult, Error> {
    let project = context.project
        .expect("The project is required for resolving a workspace package");

    let registry_base
        = http_npm::get_registry_for_ident(&project.config, Some(&params.ident), false)?;
    let registry_path
        = npm::registry_url_for_one_version(&params.ident, &params.version);

    let authorization
        = http_npm::get_authorization(&http_npm::GetAuthorizationOptions {
            configuration: &project.config,
            http_client: &project.http_client,
            registry: &registry_base,
            ident: Some(&params.ident),
            auth_mode: http_npm::AuthorizationMode::RespectConfiguration,
            allow_oidc: false,
        }).await?;

    let locator_url
        = url::Url::parse(&format!("{}{}", registry_base, registry_path))?;

    let mut manifest: RemoteManifestWithScripts = if !project.http_client.config.is_network_enabled(&locator_url) || params.ident.scope() == Some("@jsr") {
        load_manifest_from_full_metadata(context, &registry_base, authorization.as_deref(), params).await?
    } else {
        let bytes
            = http_npm::get(&http_npm::NpmHttpParams {
                http_client: &project.http_client,
                registry: &registry_base,
                path: &registry_path,
                authorization: authorization.as_deref(),
                otp: None,
            }).await?;

        JsonDocument::hydrate_from_slice(&bytes[..])?
    };

    fix_manifest(&mut manifest);

    // Locators imported from other lockfiles don't say whether the package
    // is stored at a non-conventional url; we use the one from the registry,
    // as a regular resolution would.
    let locator = match (&params.url, &manifest.remote.dist) {
        (None, Some(dist)) if !npm::is_conventional_tarball_url(&registry_base, &params.ident, &params.version, dist.tarball.clone()) => {
            Locator::new(locator.ident.clone(), RegistryReference {
                ident: params.ident.clone(),
                version: params.version.clone(),
                url: Some(UrlEncoded::new(dist.tarball.clone())),
            }.into())
        },

        _ => locator.clone(),
    };

    let resolution
        = Resolution::from_remote_manifest(locator, manifest.remote.clone());

    resolution.into_resolution_result(context)
}

#[cfg(test)]
mod tests {
    use zpm_parsers::JsonDocument;
    use zpm_utils::ToFileString;

    use super::{
        NODE_GYP_IDENT,
        RemoteManifestWithScripts,
        fix_manifest,
    };

    fn injects_node_gyp(json: &str) -> bool {
        let mut manifest: RemoteManifestWithScripts
            = JsonDocument::hydrate_from_slice(json.as_bytes()).unwrap();

        fix_manifest(&mut manifest);

        manifest.remote.dependencies.contains_key(&NODE_GYP_IDENT)
    }

    #[test]
    fn it_injects_node_gyp_when_a_script_uses_it() {
        assert!(injects_node_gyp(r#"{"scripts": {"install": "node-gyp rebuild"}}"#));
        assert!(injects_node_gyp(r#"{"scripts": {"install": "prebuild-install || node-gyp rebuild"}}"#));
        assert!(injects_node_gyp(r#"{"scripts": {"build": "node-gyp rebuild"}}"#));
        assert!(injects_node_gyp(r#"{"gypfile": true, "scripts": {"build": "node-gyp rebuild"}}"#));
    }

    #[test]
    fn it_doesnt_inject_node_gyp_when_no_script_uses_it() {
        assert!(!injects_node_gyp(r#"{}"#));
        assert!(!injects_node_gyp(r#"{"scripts": {"install": "node install.js"}}"#));
        assert!(!injects_node_gyp(r#"{"gypfile": false, "scripts": {"install": "node install.js"}}"#));
    }

    #[test]
    fn it_doesnt_inject_node_gyp_for_development_scripts_when_gypfile_is_false() {
        assert!(!injects_node_gyp(r#"{"gypfile": false, "scripts": {"build-release": "node-gyp rebuild --release"}}"#));
    }

    #[test]
    fn it_injects_node_gyp_for_install_scripts_when_gypfile_is_false() {
        assert!(injects_node_gyp(r#"{"gypfile": false, "scripts": {"preinstall": "node-gyp configure"}}"#));
        assert!(injects_node_gyp(r#"{"gypfile": false, "scripts": {"install": "prebuild-install || node-gyp rebuild"}}"#));
        assert!(injects_node_gyp(r#"{"gypfile": false, "scripts": {"postinstall": "node-gyp rebuild"}}"#));
    }

    #[test]
    fn it_only_lets_the_false_boolean_restrict_the_node_gyp_injection() {
        assert!(injects_node_gyp(r#"{"gypfile": "false", "scripts": {"build": "node-gyp rebuild"}}"#));
        assert!(injects_node_gyp(r#"{"gypfile": 0, "scripts": {"build": "node-gyp rebuild"}}"#));
        assert!(injects_node_gyp(r#"{"gypfile": null, "scripts": {"build": "node-gyp rebuild"}}"#));
    }

    #[test]
    fn it_doesnt_inject_node_gyp_when_already_declared() {
        let mut manifest: RemoteManifestWithScripts
            = JsonDocument::hydrate_from_slice(br#"{"dependencies": {"node-gyp": "^10.0.0"}, "scripts": {"install": "node-gyp rebuild"}}"#).unwrap();

        fix_manifest(&mut manifest);

        assert_eq!(manifest.remote.dependencies.get(&NODE_GYP_IDENT).unwrap().range.to_file_string(), "^10.0.0");
    }
}
