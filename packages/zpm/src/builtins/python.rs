//! The `@yarnpkg/python` builtin package, which provides CPython through the
//! python-build-standalone distributions (the `pythonDownloadMirror`
//! setting).
//!
//! Like `@yarnpkg/node`, the package is abstract: it resolves to one
//! variant per platform, and only the variant matching the current system
//! gets fetched.
//!
//! The python-build-standalone builds are published in releases named after
//! the date they were made on (`20241016`), and a same Python version can be
//! found in multiple releases. To make sure the lockfile always describes the
//! exact same build, the release tag is stored as the prerelease component
//! of the locators (`@yarnpkg/python@builtin:3.12.7-20241016`), while the
//! version of the package is the Python version itself (`3.12.7`).

use std::{borrow::Cow, collections::BTreeMap, iter::once, str::FromStr};

use itertools::Itertools;
use serde::Serialize;
use zpm_formats::{Entry, iter_ext::IterExt};
use zpm_parsers::JsonDocument;
use zpm_primitives::{BuiltinRange, BuiltinReference, Descriptor, Ident, Locator, Range, Reference};
use zpm_semver::{Version, VersionRc};
use zpm_utils::{Cpu, EcoVec, Libc, Os, Path, RawPath, System, ToFileString};

use crate::{
    error::Error,
    fetchers::PackageData,
    install::{FetchResult, InstallContext, IntoResolutionResult, ResolutionResult},
    lockfile::Lockfile,
    manifest::bin::BinField,
    npm::NpmEntryExt,
    python_interpreter::{fetch_latest_standalone_release, fetch_standalone_sums, standalone_release},
    resolvers::Resolution,
};

struct PlatformVariant {
    system: System,
    name: &'static str,
    triple: &'static str,
}

impl PlatformVariant {
    const fn new(system: System, name: &'static str, triple: &'static str) -> Self {
        Self {system, name, triple}
    }

    fn find(ident: &Ident) -> Option<&'static PlatformVariant> {
        PLATFORM_VARIANTS.iter()
            .find(|variant| ident.as_str() == format!("@yarnpkg/python-{}", variant.name))
    }

    fn is_windows(&self) -> bool {
        self.system.os == Some(Os::Windows)
    }

    /// The executable of the distribution, relative to its root. The
    /// symlinks of the distributions aren't preserved in the cache, so the
    /// Unix binaries are referenced by their real name (`bin/python3.12`
    /// rather than `bin/python3`).
    fn bin_file(&self, version: &Version) -> String {
        match self.is_windows() {
            true => "python.exe".to_string(),
            false => format!("bin/python{}.{}", version.major, version.minor),
        }
    }
}

static PLATFORM_VARIANTS: &[PlatformVariant] = &[
    PlatformVariant::new(System::new(Some(Cpu::X86_64), Some(Os::Linux), Some(Libc::Glibc)), "linux-x64", "x86_64-unknown-linux-gnu"),
    PlatformVariant::new(System::new(Some(Cpu::Aarch64), Some(Os::Linux), Some(Libc::Glibc)), "linux-arm64", "aarch64-unknown-linux-gnu"),
    PlatformVariant::new(System::new(Some(Cpu::X86_64), Some(Os::Linux), Some(Libc::Musl)), "linux-x64-musl", "x86_64-unknown-linux-musl"),
    PlatformVariant::new(System::new(Some(Cpu::Aarch64), Some(Os::Linux), Some(Libc::Musl)), "linux-arm64-musl", "aarch64-unknown-linux-musl"),
    PlatformVariant::new(System::new(Some(Cpu::X86_64), Some(Os::MacOS), None), "darwin-x64", "x86_64-apple-darwin"),
    PlatformVariant::new(System::new(Some(Cpu::Aarch64), Some(Os::MacOS), None), "darwin-arm64", "aarch64-apple-darwin"),
    PlatformVariant::new(System::new(Some(Cpu::X86_64), Some(Os::Windows), None), "win-x64", "x86_64-pc-windows-msvc"),
    PlatformVariant::new(System::new(Some(Cpu::Aarch64), Some(Os::Windows), None), "win-arm64", "aarch64-pc-windows-msvc"),
];

/// The name of the python-build-standalone asset for the given build.
fn asset_name(version: &Version, tag: &str, triple: &str) -> String {
    format!("cpython-{}+{}-{}-install_only_stripped.tar.gz", version.to_file_string(), tag, triple)
}

/// A Python build, as stored in the locators: the Python version, with the
/// python-build-standalone release tag as prerelease component.
fn build_version(version: &Version, tag: &str) -> Version {
    let rc = match tag.parse::<u64>() {
        Ok(number) => VersionRc::Number(number),
        Err(_) => VersionRc::String(tag.into()),
    };

    Version {
        rc: Some(EcoVec::from([rc])),
        ..version.clone()
    }
}

/// The opposite of [`build_version`]: splits a build into its Python
/// version and its release tag.
fn split_build_version(build: &Version) -> Option<(Version, String)> {
    let [rc] = build.rc.as_ref()?.as_slice() else {
        return None;
    };

    let tag = match rc {
        VersionRc::Number(number) => number.to_string(),
        VersionRc::String(string) => string.to_string(),
    };

    let version = Version {
        rc: None,
        ..build.clone()
    };

    Some((version, tag))
}

/// Finds the build to use for the given range. Ranges that pin a specific
/// build (`3.12.7-20241016`) are used as-is; the others are resolved
/// against the latest python-build-standalone release, which contains the
/// latest patch of each supported Python minor.
async fn resolve_python_build(context: &InstallContext<'_>, descriptor: &Descriptor, range: &zpm_semver::Range) -> Result<Version, Error> {
    if let Some(build) = range.exact_version() {
        if split_build_version(&build).is_some() {
            return Ok(build);
        }
    }

    let project = context.project
        .expect("The project is required for resolving a Python build");

    let release
        = fetch_latest_standalone_release(&project.config, &project.http_client).await?;

    let sums
        = fetch_standalone_sums(&project.http_client, &release).await?;

    // All platforms are built as part of the same release, so we only need
    // to look at one of them to know which versions are available.
    let reference_suffix
        = format!("+{}-{}-install_only_stripped.tar.gz", release.tag, PLATFORM_VARIANTS[0].triple);

    let highest_matching_version
        = sums.iter()
            .filter_map(|(_, filename)| filename.strip_prefix("cpython-")?.strip_suffix(&reference_suffix))
            // Skip the prereleases (`3.15.0a1`), whose versions aren't semver
            .filter_map(|version| Version::from_str(version).ok())
            .filter(|version| version.rc.is_none() && range.check(version))
            .max();

    let version
        = highest_matching_version
            .ok_or_else(|| Error::NoCandidatesFound(descriptor.range.clone()))?;

    Ok(build_version(&version, &release.tag))
}

/// The Python version the `.python-version` file of the project resolves
/// to (`3.12.7`), if it has one. It's the version the PyPI packages
/// get resolved for, unless an island says otherwise.
///
/// It has to be known before the PyPI packages get resolved, which happens
/// in parallel to the resolution of the other packages, so we compute it
/// upfront: from the lockfile when it already pins a build, or by resolving
/// the range otherwise (which is what the regular resolution would do).
pub async fn resolve_engine_python_version(context: &InstallContext<'_>, lockfile: &Lockfile) -> Result<Option<String>, Error> {
    let Some(project) = context.project else {
        return Ok(None);
    };

    let root_workspace
        = project.root_workspace();

    let Some(range) = &project.engines.python else {
        return Ok(None);
    };

    // When the root workspace declares @yarnpkg/python itself, that's the
    // build that gets installed (cf `resolve_workspace`)
    let descriptor
        = root_workspace.manifest.iter_hard_dependencies()
            .find(|dependency| dependency.ident.as_str() == "@yarnpkg/python")
            .map(|dependency| dependency.descriptor.clone())
            .unwrap_or_else(|| Descriptor::new(Ident::new("@yarnpkg/python"), BuiltinRange {range: range.clone()}.into()));

    let Range::Builtin(params) = &descriptor.range else {
        return Ok(None);
    };

    let locked_locator = match context.enforced_resolutions.get(&descriptor) {
        Some(enforced_locator) => enforced_locator.clone(),
        None => lockfile.resolutions.get(&descriptor).cloned(),
    };

    let build = match locked_locator.map(|locator| locator.reference) {
        Some(Reference::Builtin(reference)) => reference.version,
        _ => resolve_python_build(context, &descriptor, &params.range).await?,
    };

    Ok(split_build_version(&build).map(|(version, _)| version.to_file_string()))
}

/// The Python version of an island with a `.python-version` file of its
/// own: the build the island has locked, or the one the range resolves to.
pub async fn resolve_island_python_version(context: &InstallContext<'_>, lockfile: &Lockfile, island_id: &str, range: &zpm_semver::Range) -> Result<Option<String>, Error> {
    let descriptor
        = Descriptor::new(Ident::new("@yarnpkg/python"), BuiltinRange {range: range.clone()}.into());

    let locked_locator = match context.enforced_resolutions.get(&descriptor) {
        Some(enforced_locator) => enforced_locator.clone(),
        None => lockfile.islands.get(island_id).and_then(|island| island.resolutions.get(&descriptor)).cloned(),
    };

    let build = match locked_locator.map(|locator| locator.reference) {
        Some(Reference::Builtin(reference)) => reference.version,
        _ => resolve_python_build(context, &descriptor, range).await?,
    };

    Ok(split_build_version(&build).map(|(version, _)| version.to_file_string()))
}

pub async fn resolve_python_descriptor(context: &InstallContext<'_>, descriptor: &Descriptor, params: &BuiltinRange) -> Result<ResolutionResult, Error> {
    let build
        = resolve_python_build(context, descriptor, &params.range).await?;

    let locator = descriptor.resolve_with(BuiltinReference {
        version: build.clone(),
    }.into());

    build_python_parent_resolution(context, locator, &build)
}

/// Locator-side counterpart of [`resolve_python_descriptor`], used when the
/// locator is read from the lockfile.
pub async fn resolve_python_locator(context: &InstallContext<'_>, locator: &Locator, build: &Version) -> Result<ResolutionResult, Error> {
    build_python_parent_resolution(context, locator.clone(), build)
}

fn build_python_parent_resolution(context: &InstallContext<'_>, locator: Locator, build: &Version) -> Result<ResolutionResult, Error> {
    let (version, _)
        = split_build_version(build)
            .ok_or_else(|| Error::InvalidResolution(format!("Invalid Python build: {}", build.to_file_string())))?;

    let variants = PLATFORM_VARIANTS.iter().map(|variant| {
        let name
            = format!("@yarnpkg/python-{}", variant.name);
        let range
            = zpm_semver::Range::exact(build.clone());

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

pub async fn resolve_python_variant_descriptor(context: &InstallContext<'_>, descriptor: &Descriptor, range: &zpm_semver::Range) -> Result<ResolutionResult, Error> {
    let build
        = resolve_python_build(context, descriptor, range).await?;

    let locator = descriptor.resolve_with(BuiltinReference {
        version: build.clone(),
    }.into());

    resolve_python_variant_locator(context, &locator, &build).await
}

pub async fn resolve_python_variant_locator(context: &InstallContext<'_>, locator: &Locator, build: &Version) -> Result<ResolutionResult, Error> {
    let variant
        = PlatformVariant::find(&locator.ident)
            .ok_or(Error::Unsupported)?;

    let (version, _)
        = split_build_version(build)
            .ok_or_else(|| Error::InvalidResolution(format!("Invalid Python build: {}", build.to_file_string())))?;

    // The binaries are listed in the resolution so that the package can be
    // lazy (cf the `lazy` module)
    let bin_path
        = Path::from_str(&variant.bin_file(&version)).unwrap();

    let mut resolution
        = Resolution::new_empty(locator.clone(), version);

    resolution.requirements = variant.system.to_requirements();
    resolution.bin = BTreeMap::from([
        ("python".to_string(), bin_path.clone()),
        ("python3".to_string(), bin_path),
    ]);

    resolution.into_resolution_result(context)
}

pub async fn fetch_python_locator<'a>(context: &InstallContext<'a>, locator: &Locator, build: &Version, is_mock_request: bool) -> Result<FetchResult, Error> {
    let variant
        = PlatformVariant::find(&locator.ident)
            .ok_or(Error::Unsupported)?;

    if is_mock_request {
        let archive_path = context.package_cache.unwrap()
            .key_path(locator, ".zip");

        let package_directory = archive_path
            .with_join(&locator.ident.nm_subdir());

        return Ok(FetchResult::new_mock(archive_path, package_directory));
    }

    let project = context.project
        .expect("The project is required for fetching a Python build");

    let (version, tag)
        = split_build_version(build)
            .ok_or_else(|| Error::InvalidResolution(format!("Invalid Python build: {}", build.to_file_string())))?;

    let release
        = standalone_release(&project.config, &tag);

    let file_name
        = asset_name(&version, &tag, variant.triple);

    let package_cache = context.package_cache
        .expect("The package cache is required for fetching Python builds");
    let cache_packer
        = package_cache.packer();

    let package_subdir
        = locator.ident.nm_subdir();
    let package_subdir_for_entries
        = package_subdir.clone();
    let locator_ident
        = locator.ident.clone();
    let bin_file
        = variant.bin_file(&version);
    let system_os
        = variant.system.os.clone();
    let system_arch
        = variant.system.arch.clone();
    let system_libc
        = variant.system.libc.clone();
    let version_str
        = version.to_file_string();

    let cached_blob = package_cache.ensure_blob(locator.clone(), ".zip", || async move {
        let sums
            = fetch_standalone_sums(&project.http_client, &release).await?;

        let expected_checksum
            = sums.into_iter()
                .find(|(_, name)| *name == file_name)
                .map(|(sha, _)| sha)
                .ok_or_else(|| Error::InvalidResolution(format!("No python-build-standalone build named {} in release {}", file_name, tag)))?;

        let (_, bytes)
            = project.http_client.get(format!("{}/{}", release.prefix, file_name))?
                .send_bytes().await?;

        let archive = tokio::task::spawn_blocking(move || -> Result<Vec<u8>, Error> {
            let actual_checksum = {
                use sha2::Digest;
                hex::encode(sha2::Sha256::digest(&bytes))
            };

            if actual_checksum != expected_checksum {
                return Err(Error::InvalidResolution(format!("Checksum mismatch for {}", file_name)));
            }

            let tar_data
                = zpm_formats::tar::unpack_tgz(&bytes)?;

            // Symlinks aren't part of the entries; the binaries are
            // referenced by their real names, so nothing depends on them
            let dist_entries
                = zpm_formats::tar::entries_from_tar(&tar_data)?;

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

            let bin_path = RawPath {
                raw: bin_file.clone(),
                path: Path::from_str(&bin_file).unwrap(),
            };

            let manifest = GeneratedManifest {
                name: locator_ident.as_str(),
                version: version_str.as_str(),
                os: system_os.as_ref().unwrap(),
                cpu: system_arch.as_ref().unwrap(),
                libc: system_libc.as_ref(),
                prefer_unplugged: true,
                bin: BinField::Map(BTreeMap::from([
                    (Ident::from_str("python").unwrap(), bin_path.clone()),
                    (Ident::from_str("python3").unwrap(), bin_path),
                ])),
            };

            let serialized_manifest
                = format!("{}\n", JsonDocument::to_string(&manifest)?);

            let entries
                = dist_entries
                    .into_iter()
                    .strip_first_segment()
                    .filter(|entry| entry.name.as_str() != "package.json")
                    .chain(once(Entry::new_file(Path::from_str("package.json").unwrap(), Cow::Owned(serialized_manifest.into_bytes()))))
                    .prepare_platform_entries(&package_subdir_for_entries)?;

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

#[cfg(test)]
mod tests {
    use std::str::FromStr;

    use zpm_semver::Version;
    use zpm_utils::ToFileString;

    use super::{asset_name, build_version, split_build_version};

    #[test]
    fn stores_the_release_tag_in_the_build_version() {
        let version
            = Version::from_str("3.12.7").unwrap();

        let build
            = build_version(&version, "20241016");

        assert_eq!(build.to_file_string(), "3.12.7-20241016");
        assert_eq!(split_build_version(&build), Some((version, "20241016".to_string())));
    }

    #[test]
    fn rejects_versions_without_release_tag() {
        assert_eq!(split_build_version(&Version::from_str("3.12.7").unwrap()), None);
    }

    #[test]
    fn computes_the_asset_names() {
        let version
            = Version::from_str("3.12.7").unwrap();

        assert_eq!(asset_name(&version, "20241016", "x86_64-unknown-linux-gnu"), "cpython-3.12.7+20241016-x86_64-unknown-linux-gnu-install_only_stripped.tar.gz");
    }
}
