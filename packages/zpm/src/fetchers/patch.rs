use zpm_formats::{iter_ext::IterExt, zip::ZipSupport};
use zpm_parsers::JsonDocument;
use zpm_primitives::{Ident, Locator, PatchReference};
use zpm_utils::{Hash64, Path};

use crate::{
    error::Error, install::{FetchResult, InstallContext, InstallOpResult}, manifest::RemoteManifest, misc::unpack_brotli_data, npm::NpmEntryExt, patch::apply::apply_patch, resolvers::Resolution
};

use super::PackageData;

const BUILTIN_PATCHES: &[(&str, &[u8])] = &[
    ("fsevents", std::include_bytes!("../../patches/fsevents.brotli.dat")),
    ("resolve", std::include_bytes!("../../patches/resolve.brotli.dat")),
    ("typescript", std::include_bytes!("../../patches/typescript.brotli.dat")),
];

pub fn has_builtin_patch(ident: &Ident) -> bool {
    BUILTIN_PATCHES.iter()
        .any(|(name, _)| *name == ident.as_str())
}

/**
 * Checksum of a patch file, as stored in the `&checksum=` segment of patch
 * locators; shared with the up-to-date fast path, which re-derives it to
 * detect changes.
 *
 * The patch parser treats `\r\n`, `\r` and `\n` alike, so a patch checked
 * out with either line-ending convention applies the same way and must
 * hash the same way as well.
 */
pub fn compute_patch_checksum(patch_content: &str) -> Hash64 {
    Hash64::from_data(zpm_utils::normalize_line_endings(patch_content.as_bytes()))
}

pub async fn fetch_locator<'a>(context: &InstallContext<'a>, locator: &Locator, params: &PatchReference, is_mock_request: bool, dependencies: Vec<InstallOpResult>) -> Result<FetchResult, Error> {
    let package_cache = context.package_cache
        .expect("The package cache is required to fetch a patch package");

    if is_mock_request {
        let archive_path = package_cache
            .key_path(locator, ".zip");

        let package_directory = archive_path
            .with_join(&locator.ident.nm_subdir());

        return Ok(FetchResult::new_mock(archive_path, package_directory));
    }

    let project = context.project
        .expect("The project is required to fetch a patch package");

    let mut dependencies_it
        = dependencies.iter();

    let parent_data = locator.reference.must_bind()
        .then(|| dependencies_it.next().unwrap().as_fetched());

    let mut is_builtin = false;

    let patch_content = match params.path.as_str() {
        "<builtin>" => {
            let compressed_patch = BUILTIN_PATCHES.iter()
                .find(|(name, _)| name == &locator.ident.as_str())
                .unwrap()
                .1;

            is_builtin = true;

            unpack_brotli_data(compressed_patch)?
        },

        path => {
            let patch_path = if let Some(project_relative_path) = path.strip_prefix("~/") {
                project.project_cwd
                    .with_join_str(project_relative_path)
            } else if Path::try_from(path).map(|path| path.is_absolute()).unwrap_or(false) {
                Path::try_from(path)?
            } else {
                let parent_data
                    = parent_data.expect("Expected parent data to be fetched when the patchfile is relative to the parent package");

                parent_data.package_data.context_directory()
                    .with_join_str(path)
            };

            // A patch file that doesn't exist is a mistake in the project rather
            // than an I/O failure; the error must tell which file is expected.
            patch_path.fs_read_text_with_zip().map_err(|err| match err.io_kind() {
                Some(std::io::ErrorKind::NotFound | std::io::ErrorKind::NotADirectory) => Error::PatchFileNotFound {
                    path: patch_path.clone(),
                    package: params.inner.0.clone(),
                    dependent: locator.parent.as_deref().cloned(),
                },

                _ => err.into(),
            })?
        },
    };

    let patch_checksum
        = compute_patch_checksum(&patch_content);

    let reference = PatchReference {
        inner: params.inner.clone(),
        path: params.path.clone(),
        checksum: Some(patch_checksum),
    }.into();

    let locator
        = Locator::new_bound(locator.ident.clone(), reference, locator.parent.clone());

    let original_data
        = dependencies_it.next().unwrap().as_fetched();

    let package_cache
        = context.package_cache
            .expect("The package cache is required to fetch a patch package");

    let cache_packer
        = package_cache.packer();

    let package_subdir
        = locator.ident.nm_subdir();

    let package_subdir_for_entries
        = package_subdir.clone();

    let cached_blob = package_cache.upsert_blob(locator.clone(), ".zip", || async {
        // Extract owned data from references before spawn_blocking
        let original_bytes = match &original_data.package_data {
            PackageData::Zip {archive_path, ..} => Some(archive_path.fs_read()?),
            _ => None,
        };

        let original_package_directory = match &original_data.package_data {
            PackageData::Local {package_directory, ..} => Some(package_directory.clone()),
            _ => None,
        };

        let original_package_subpath = match &original_data.package_data {
            PackageData::Zip {..} => Some(original_data.package_data.package_subpath()),
            _ => None,
        };

        let is_unsupported = matches!(&original_data.package_data, PackageData::Abstract | PackageData::MissingZip {..});

        let archive = tokio::task::spawn_blocking(move || -> Result<Vec<u8>, Error> {
            if is_unsupported {
                return Err(Error::Unsupported);
            }

            let original_entries = if let Some(ref bytes) = original_bytes {
                zpm_formats::zip::entries_from_zip(bytes)?
                    .into_iter()
                    .strip_path_prefix(&original_package_subpath.unwrap())
                    .collect::<Vec<_>>()
            } else if let Some(ref dir) = original_package_directory {
                zpm_formats::entries_from_folder(dir)?
            } else {
                return Err(Error::Unsupported);
            };

            let package_json_entry
                = original_entries
                    .first()
                    .ok_or(Error::MissingPackageManifest)?;

            let manifest: RemoteManifest
                = JsonDocument::hydrate_from_slice(&package_json_entry.data)?;

            let package_version
                = manifest.version
                    .unwrap_or_default();

            let patched_entries = match is_builtin {
                true => {
                    apply_patch(original_entries.clone(), &patch_content, &package_version)
                        .unwrap_or(original_entries)
                },

                false => {
                    apply_patch(original_entries, &patch_content, &package_version)?
                },
            };

            let patched_entries = patched_entries
                .into_iter()
                .prepare_npm_entries(&package_subdir_for_entries)?;

            cache_packer.pack(patched_entries)
        }).await??;

        Ok(archive)
    }).await?;

    let package_json_entry
        = zpm_formats::zip::first_entry_from_zip(&cached_blob.data)?;

    let manifest: RemoteManifest
        = JsonDocument::hydrate_from_slice(&package_json_entry.data)?;

    let resolution
        = Resolution::from_remote_manifest(locator.clone(), manifest);

    let package_directory = cached_blob.info.path
        .with_join(&package_subdir);

    Ok(FetchResult {
        resolution: Some(resolution),
        package_data: PackageData::Zip {
            archive_path: cached_blob.info.path,
            checksum: cached_blob.info.checksum,
            context_directory: package_directory.clone(),
            package_directory,
        },
    })
}
