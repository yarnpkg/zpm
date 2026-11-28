use std::{borrow::Cow, collections::BTreeMap, iter::once, str::FromStr};

use itertools::Itertools;
use serde::{Deserialize, Serialize};
use zpm_formats::{Entry, iter_ext::IterExt};
use zpm_config::NodeBuild;
use zpm_parsers::JsonDocument;
use zpm_primitives::{BuiltinRange, BuiltinReference, Descriptor, Ident, Locator};
use zpm_utils::{Cpu, Libc, Os, Path, RawPath, Requirements, System, ToFileString};

use crate::{
    error::Error, fetchers::PackageData, install::{FetchResult, InstallContext, IntoResolutionResult, ResolutionResult}, manifest::bin::BinField, npm::NpmEntryExt, resolvers::Resolution
};

/// Who publishes a build of Node.js, and so where it's downloaded from.
#[derive(Clone, Copy, PartialEq, Eq)]
enum BuildSource {
    /// The Node.js releases themselves (the `nodeDistUrl` setting).
    Official,

    /// The Node.js project's "unofficial builds", which cover platforms the
    /// releases don't (the `nodeUnofficialDistUrl` setting).
    Unofficial,
}

struct PlatformVariant {
    system: System,
    file_name: &'static str,
    bin_file: &'static str,
    source: BuildSource,
}

impl PlatformVariant {
    const fn new(system: System, file_name: &'static str, bin_file: &'static str, source: BuildSource) -> Self {
        Self {system, file_name, bin_file, source}
    }

    fn find(ident: &Ident) -> Option<&'static PlatformVariant> {
        PLATFORM_VARIANTS.iter()
            .find(|variant| ident.as_str() == format!("@yarnpkg/node-{}", variant.file_name))
    }

    /// Whether the variant is part of `@yarnpkg/node` under the given
    /// `nodeBuild` setting.
    fn is_enabled(&self, node_build: NodeBuild) -> bool {
        self.source == BuildSource::Official || node_build == NodeBuild::UnofficialMusl
    }

    /// The systems the variant gets installed on.
    ///
    /// The official Linux builds only run on glibc. That's only spelled out
    /// when the musl builds are there to take over on the other systems;
    /// without them the official builds remain what every Linux system gets,
    /// as it's always been.
    fn requirements(&self, node_build: NodeBuild) -> Requirements {
        let is_official_linux
            = self.source == BuildSource::Official && self.system.os == Some(Os::Linux);

        if is_official_linux && node_build == NodeBuild::UnofficialMusl {
            System::new(self.system.arch.clone(), self.system.os.clone(), Some(Libc::Glibc)).to_requirements()
        } else {
            self.system.to_requirements()
        }
    }
}

static PLATFORM_VARIANTS: &[PlatformVariant] = &[
    PlatformVariant::new(System::new(Some(Cpu::X86_64), Some(Os::Linux), None), "linux-x64", "bin/node", BuildSource::Official),
    PlatformVariant::new(System::new(Some(Cpu::Aarch64), Some(Os::Linux), None), "linux-arm64", "bin/node", BuildSource::Official),
    PlatformVariant::new(System::new(Some(Cpu::X86_64), Some(Os::MacOS), None), "darwin-x64", "bin/node", BuildSource::Official),
    PlatformVariant::new(System::new(Some(Cpu::Aarch64), Some(Os::MacOS), None), "darwin-arm64", "bin/node", BuildSource::Official),
    PlatformVariant::new(System::new(Some(Cpu::X86_64), Some(Os::Windows), None), "win-x64", "node.exe", BuildSource::Official),
    PlatformVariant::new(System::new(Some(Cpu::Aarch64), Some(Os::Windows), None), "win-arm64", "node.exe", BuildSource::Official),
    PlatformVariant::new(System::new(Some(Cpu::X86_64), Some(Os::Linux), Some(Libc::Musl)), "linux-x64-musl", "bin/node", BuildSource::Unofficial),
    PlatformVariant::new(System::new(Some(Cpu::Aarch64), Some(Os::Linux), Some(Libc::Musl)), "linux-arm64-musl", "bin/node", BuildSource::Unofficial),
];

fn node_build(context: &InstallContext<'_>) -> NodeBuild {
    context.project
        .map_or(NodeBuild::Official, |project| project.config.settings.node_build.value)
}

pub async fn resolve_nodejs_version(context: &InstallContext<'_>, range: &zpm_semver::Range) -> Result<Option<zpm_semver::Version>, Error> {
    if let Some(version) = range.exact_version() {
        return Ok(Some(version));
    }

    let project = context.project
        .expect("The project is required for resolving a workspace package");

    // The unofficial builds are made after the releases they follow, and
    // not for all of them: when they're part of the package, a release can
    // only be picked once every one of them exists. Their own index is what
    // tells; it lists the builds of each release, which mirrors may omit.
    let unofficial_variants
        = PLATFORM_VARIANTS.iter()
            .filter(|variant| variant.source == BuildSource::Unofficial && variant.is_enabled(node_build(context)))
            .collect_vec();

    let dist_url = match unofficial_variants.is_empty() {
        true => &project.config.settings.node_dist_url.value,
        false => &project.config.settings.node_unofficial_dist_url.value,
    };

    let release_url
        = format!("{}/index.json", dist_url);

    let text
        = project.http_client.get(&release_url)?.send_text().await?;

    #[derive(Deserialize)]
    struct NodejsManifest {
        version: zpm_semver::Version,

        #[serde(default)]
        files: Option<Vec<String>>,
    }

    let releases: Vec<NodejsManifest>
        = JsonDocument::hydrate_from_str(&text)?;

    let highest_matching_version
        = releases.into_iter()
            .filter(|release| range.check(&release.version))
            .filter(|release| release.files.as_ref().is_none_or(|files| {
                unofficial_variants.iter().all(|variant| files.iter().any(|file| file == variant.file_name))
            }))
            .max_by(|a, b| a.version.cmp(&b.version))
            .map(|release| release.version);

    Ok(highest_matching_version)
}

pub async fn resolve_nodejs_descriptor(context: &InstallContext<'_>, descriptor: &Descriptor, params: &BuiltinRange) -> Result<ResolutionResult, Error> {
    let version
        = resolve_nodejs_version(context, &params.range).await?
            .ok_or(Error::NoCandidatesFound(descriptor.range.clone()))?;

    let locator = descriptor.resolve_with(BuiltinReference {
        version: version.clone(),
    }.into());

    build_nodejs_parent_resolution(context, locator, version)
}

/// Locator-side counterpart of [`resolve_nodejs_descriptor`]: used
/// when zpm re-resolves a `@yarnpkg/node@builtin:<version>` entry
/// straight from the lockfile (e.g. under `--refresh-lockfile`),
/// where the locator is already known and the version is read off
/// it instead of recomputing it from a range.
pub async fn resolve_nodejs_locator(context: &InstallContext<'_>, locator: &Locator, version: &zpm_semver::Version) -> Result<ResolutionResult, Error> {
    build_nodejs_parent_resolution(context, locator.clone(), version.clone())
}

fn build_nodejs_parent_resolution(context: &InstallContext<'_>, locator: Locator, version: zpm_semver::Version) -> Result<ResolutionResult, Error> {
    let node_build
        = node_build(context);

    let variants = PLATFORM_VARIANTS.iter().filter(|variant| variant.is_enabled(node_build)).map(|variant| {
        let name
            = format!("@yarnpkg/node-{}", variant.file_name);
        let range
            = zpm_semver::Range::exact(version.clone());

        Descriptor::new(Ident::new(name), BuiltinRange {range}.into())
    }).collect_vec();

    let mut resolution
        = Resolution::new_empty(locator, version);

    resolution.variants = variants;

    let mut resolution_result
        = resolution.into_resolution_result(context)?;

    resolution_result.package_data = Some(PackageData::Abstract);

    Ok(resolution_result)
}

pub async fn resolve_nodejs_variant_descriptor(context: &InstallContext<'_>, descriptor: &Descriptor, range: &zpm_semver::Range) -> Result<ResolutionResult, Error> {
    let variant
        = PlatformVariant::find(&descriptor.ident)
            .ok_or(Error::Unsupported)?;

    let version
        = resolve_nodejs_version(context, range).await?
            .ok_or(Error::NoCandidatesFound(descriptor.range.clone()))?;

    let locator = descriptor.resolve_with(BuiltinReference {
        version: version.clone(),
    }.into());

    let mut resolution
        = Resolution::new_empty(locator, version);

    resolution.requirements = variant.requirements(node_build(context));

    resolution.into_resolution_result(context)
}

pub async fn resolve_nodejs_variant_locator(context: &InstallContext<'_>, locator: &Locator, version: &zpm_semver::Version) -> Result<ResolutionResult, Error> {
    let variant
        = PlatformVariant::find(&locator.ident)
            .ok_or(Error::Unsupported)?;

    let mut resolution
        = Resolution::new_empty(locator.clone(), version.clone());

    resolution.requirements = variant.requirements(node_build(context));

    resolution.into_resolution_result(context)
}

pub async fn fetch_nodejs_locator<'a>(context: &InstallContext<'a>, locator: &Locator, version: &zpm_semver::Version, is_mock_request: bool) -> Result<FetchResult, Error> {
    let variant
        = PlatformVariant::find(&locator.ident)
            .ok_or(Error::Unsupported)?;

    let system
        = &variant.system;
    let file_name
        = variant.file_name;
    let bin_file
        = variant.bin_file;

    if is_mock_request {
        let archive_path = context.package_cache.unwrap()
            .key_path(locator, ".zip");

        let package_directory = archive_path
            .with_join(&locator.ident.nm_subdir());

        return Ok(FetchResult::new_mock(archive_path, package_directory));
    }

    let project = context.project
        .expect("The project is required for fetching a nodejs package");

    let version_str
        = version.to_file_string();

    // The Windows builds are only distributed as zip archives
    let is_zip_dist
        = system.os == Some(Os::Windows);

    let dist_url = match variant.source {
        BuildSource::Official => &project.config.settings.node_dist_url.value,
        BuildSource::Unofficial => &project.config.settings.node_unofficial_dist_url.value,
    };

    let url
        = format!("{}/v{}/node-v{}-{}.{}", dist_url, version_str, version_str, file_name, if is_zip_dist {"zip"} else {"tar.gz"});

    let package_cache = context.package_cache
        .expect("The package cache is required for fetching npm packages");
    let cache_packer
        = package_cache.packer();

    let package_subdir
        = locator.ident.nm_subdir();
    let package_subdir_for_entries
        = package_subdir.clone();
    let locator_ident
        = locator.ident.clone();
    let bin_file
        = bin_file.to_string();
    let system_os
        = system.os.clone();
    let system_arch
        = system.arch.clone();
    let system_libc
        = system.libc.clone();

    let cached_blob = package_cache.ensure_blob(locator.clone(), ".zip", || async move {
        let (_, bytes)
            = project.http_client.get(&url)?
                .send_bytes().await?;

        let archive = tokio::task::spawn_blocking(move || -> Result<Vec<u8>, Error> {
            let tar_data;

            let dist_entries = match is_zip_dist {
                true => {
                    zpm_formats::zip::entries_from_zip(&bytes)?
                },

                false => {
                    tar_data = zpm_formats::tar::unpack_tgz(&bytes)?;
                    zpm_formats::tar::entries_from_tar(&tar_data)?
                },
            };

            #[derive(Serialize)]
            #[serde(rename_all = "camelCase")]
            struct GeneratedManifest<'a> {
                name: &'a str,
                version: &'a str,
                os: &'a Os,
                cpu: &'a Cpu,
                #[serde(skip_serializing_if = "Option::is_none")]
                libc: Option<&'a Libc>,
                prefer_unplugged: bool,
                bin: BinField,
            }

            let manifest = GeneratedManifest {
                name: locator_ident.as_str(),
                version: version_str.as_str(),
                os: system_os.as_ref().unwrap(),
                cpu: system_arch.as_ref().unwrap(),
                libc: system_libc.as_ref(),
                prefer_unplugged: true,
                bin: BinField::Map(BTreeMap::from([(Ident::from_str("node").unwrap(), RawPath {
                    raw: bin_file.clone(),
                    path: Path::from_str(&bin_file).unwrap(),
                })])),
            };

            let serialized_manifest
                = format!("{}\n", JsonDocument::to_string(&manifest)?);

            let entries
                = dist_entries
                    .into_iter()
                    .strip_first_segment()
                    .filter(|entry| entry.name.as_str() == bin_file.as_str())
                    .chain(once(Entry::new_file(Path::from_str("package.json").unwrap(), Cow::Owned(serialized_manifest.into_bytes()))))
                    .prepare_npm_entries(&package_subdir_for_entries)?;

            Ok(cache_packer.pack(entries)?)
        }).await??;

        Ok(archive)
    }).await?.into_info();

    let package_directory = cached_blob.path
        .with_join(&package_subdir);

    Ok(FetchResult::new(PackageData::Zip {
        archive_path: cached_blob.path,
        checksum: cached_blob.checksum,
        context_directory: package_directory.clone(),
        package_directory,
    }))
}
