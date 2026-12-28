//! Downloads the `.crate` archives, checked against the sha256 the index
//! lists for them (the checksum `Cargo.lock` records). They're stored in
//! the cache as zip archives holding the files of the crate at their root.
//! Those of the git repositories only have the hash of our own archive.

use serde::Deserialize;
use serde_json::json;
use sha2::Digest;
use zpm_formats::{Entry, iter_ext::IterExt};
use zpm_parsers::JsonDocument;
use zpm_primitives::{CargoRegistryReference, Locator};
use zpm_utils::{FromFileString, Hash64, Path};

use crate::{
    cargo::{index, repository},
    ecosystems::cargo::CrateReference,
    error::Error,
    install::{FetchResult, InstallContext},
    resolvers::cargo::{find_entry, index_client},
};

use super::PackageData;

/// The file Cargo wants in the crates that it doesn't download itself, to
/// check them against `Cargo.lock`. It's part of the archives, so that they
/// have all it takes to install them.
pub const CHECKSUM_FILE_NAME: &str = ".cargo-checksum.json";

/// The sha256 of the archive a crate got published as, from the content of
/// that file. The crates of the git repositories don't have any.
pub fn parse_checksum_file(content: &[u8]) -> Result<Option<String>, Error> {
    #[derive(Deserialize)]
    struct ChecksumFile {
        package: Option<String>,
    }

    let checksum_file: ChecksumFile
        = JsonDocument::hydrate_from_slice(content)?;

    Ok(checksum_file.package)
}

/// Cargo only checks the files that are listed; ours can't have changed
/// since the archive got checked as a whole.
fn make_checksum_file(checksum: Option<&str>) -> Result<Entry<'static>, Error> {
    let content = JsonDocument::to_string(&json!({
        "files": {},
        "package": checksum,
    }))?;

    Ok(Entry::new_file(Path::from_file_string(CHECKSUM_FILE_NAME)?, content.into_bytes().into()))
}

fn package_data(archive_path: Path, checksum: Option<Hash64>) -> PackageData {
    PackageData::Zip {
        archive_path: archive_path.clone(),
        checksum,
        context_directory: archive_path.clone(),
        package_directory: archive_path,
    }
}

/// The end of the name of the archive of a crate in the cache. This is also
/// where the repositories are checked to be approved, which applies to the
/// crates that are already there as well.
fn archive_extension(context: &InstallContext<'_>, reference: &CrateReference) -> Result<String, Error> {
    match reference {
        CrateReference::Registry(_) => {
            Ok(index_client(context).archive_extension())
        },

        CrateReference::Git(_, params) => {
            let project = context.project
                .expect("The project is required for fetching crates");

            repository::check_approved_source(project, &params.source)?;

            Ok(".zip".to_string())
        },
    }
}

pub fn try_fetch_locator_sync(context: &InstallContext<'_>, locator: &Locator, reference: &CrateReference, is_mock_request: bool) -> Result<Option<FetchResult>, Error> {
    let package_cache
        = context.package_cache
            .expect("The package cache is required for fetching crates");

    let extension
        = archive_extension(context, reference)?;

    if is_mock_request {
        let archive_path
            = package_cache.key_path(locator, &extension);

        return Ok(Some(FetchResult::new_mock(archive_path.clone(), archive_path)));
    }

    // Force the async path so that `--check-cache` downloads the archive
    // again
    if context.check_checksums {
        return Ok(None);
    }

    let cache_entry
        = package_cache.check_cache_entry(locator.clone(), &extension)?;

    Ok(cache_entry.map(|cache_entry| FetchResult::new(package_data(cache_entry.path, cache_entry.checksum))))
}

pub async fn fetch_locator(context: &InstallContext<'_>, locator: &Locator, reference: &CrateReference, is_mock_request: bool) -> Result<FetchResult, Error> {
    let package_cache
        = context.package_cache
            .expect("The package cache is required for fetching crates");

    let extension
        = archive_extension(context, reference)?;

    if is_mock_request {
        let archive_path
            = package_cache.key_path(locator, &extension);

        return Ok(FetchResult::new_mock(archive_path.clone(), archive_path));
    }

    let fetch_archive = || async {
        let cache_packer
            = package_cache.packer();

        let mut entries = match reference {
            CrateReference::Registry(params) => fetch_registry_files(context, locator, params).await?,

            CrateReference::Git(ident, params) => {
                let checkout
                    = repository::checkout(context, &params.source, &params.commit).await?;

                let ident = ident.clone();
                let params = params.clone();

                tokio::task::spawn_blocking(move || -> Result<Vec<Entry<'static>>, Error> {
                    let krate
                        = checkout.find_crate(&params.source, &ident, &params.version)?;

                    let mut entries
                        = checkout.pack_crate(krate)?;

                    entries.retain(|entry| entry.name.as_str() != CHECKSUM_FILE_NAME);
                    entries.push(make_checksum_file(None)?);

                    Ok(entries)
                }).await??
            },
        };

        tokio::task::spawn_blocking(move || {
            entries.sort_by(|a, b| a.name.cmp(&b.name));
            cache_packer.pack(entries)
        }).await?
    };

    let cached_blob
        = package_cache.ensure_checked_blob(locator.clone(), &extension, context.check_checksums, fetch_archive).await?;

    Ok(FetchResult::new(package_data(cached_blob.path, cached_blob.checksum)))
}

/// The files of a crate of the registry.
async fn fetch_registry_files(context: &InstallContext<'_>, locator: &Locator, params: &CargoRegistryReference) -> Result<Vec<Entry<'static>>, Error> {
    let project
        = context.project
            .expect("The project is required for fetching crates");

    let entry
        = find_entry(context, &params.ident, &params.version).await?;
    let index_config
        = index::fetch_index_config(&index_client(context)).await?;

    let url
        = index_config.download_url(&entry.name, &entry.version, &entry.checksum);

    let (_, bytes)
        = project.http_client.get(&url)?
            .send_bytes()
            .await?;

    if hex::encode(sha2::Sha256::digest(&bytes)) != entry.checksum {
        return Err(Error::ChecksumMismatch(locator.clone()));
    }

    tokio::task::spawn_blocking(move || -> Result<Vec<Entry<'static>>, Error> {
        let tar_data
            = zpm_formats::tar::unpack_tgz(&bytes)?;

        // The files of a crate are in a `<name>-<version>` folder
        let entries
            = zpm_formats::tar::entries_from_tar(&tar_data)?
                .into_iter()
                .strip_first_segment()
                .filter(|entry| entry.name.as_str() != CHECKSUM_FILE_NAME)
                .map(|entry| entry.into_owned())
                .chain(std::iter::once(make_checksum_file(Some(&entry.checksum))?))
                .collect();

        Ok(entries)
    }).await?
}
