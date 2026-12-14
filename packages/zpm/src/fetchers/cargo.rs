//! Downloads the `.crate` archives, checked against the sha256 the index
//! lists for them (the checksum `Cargo.lock` records). They're stored in
//! the cache as zip archives holding the files of the crate at their root.

use itertools::Itertools;
use sha2::Digest;
use zpm_formats::iter_ext::IterExt;
use zpm_primitives::{CargoRegistryReference, Locator};

use crate::{
    cargo_index,
    error::Error,
    install::{FetchResult, InstallContext},
    resolvers::cargo::find_entry,
};

use super::PackageData;

fn package_data(archive_path: zpm_utils::Path, checksum: Option<zpm_utils::Hash64>) -> PackageData {
    PackageData::Zip {
        archive_path: archive_path.clone(),
        checksum,
        context_directory: archive_path.clone(),
        package_directory: archive_path,
    }
}

pub fn try_fetch_locator_sync(context: &InstallContext<'_>, locator: &Locator, _params: &CargoRegistryReference, is_mock_request: bool) -> Result<Option<FetchResult>, Error> {
    let package_cache
        = context.package_cache
            .expect("The package cache is required for fetching crates");

    if is_mock_request {
        let archive_path
            = package_cache.key_path(locator, ".zip");

        return Ok(Some(FetchResult::new_mock(archive_path.clone(), archive_path)));
    }

    // Force the async path so that `--check-cache` downloads the archive
    // again
    if context.check_checksums {
        return Ok(None);
    }

    let cache_entry
        = package_cache.check_cache_entry(locator.clone(), ".zip")?;

    Ok(cache_entry.map(|cache_entry| FetchResult::new(package_data(cache_entry.path, cache_entry.checksum))))
}

pub async fn fetch_locator(context: &InstallContext<'_>, locator: &Locator, params: &CargoRegistryReference, is_mock_request: bool) -> Result<FetchResult, Error> {
    let package_cache
        = context.package_cache
            .expect("The package cache is required for fetching crates");

    if is_mock_request {
        let archive_path
            = package_cache.key_path(locator, ".zip");

        return Ok(FetchResult::new_mock(archive_path.clone(), archive_path));
    }

    let project
        = context.project
            .expect("The project is required for fetching crates");

    let cache_packer
        = package_cache.packer();

    let fetch_archive = || async {
        let entry
            = find_entry(context, &params.ident, &params.version).await?;
        let index_config
            = cargo_index::fetch_index_config(context).await?;

        let url
            = index_config.download_url(&entry.name, &entry.version, &entry.checksum);

        let (_, bytes)
            = project.http_client.get(&url)?
                .send_bytes()
                .await?;

        if hex::encode(sha2::Sha256::digest(&bytes)) != entry.checksum {
            return Err(Error::ChecksumMismatch(locator.clone()));
        }

        tokio::task::spawn_blocking(move || -> Result<Vec<u8>, Error> {
            let tar_data
                = zpm_formats::tar::unpack_tgz(&bytes)?;

            // The files of a crate are in a `<name>-<version>` folder
            let entries
                = zpm_formats::tar::entries_from_tar(&tar_data)?
                    .into_iter()
                    .strip_first_segment()
                    .sorted_by(|a, b| a.name.cmp(&b.name))
                    .collect::<Vec<_>>();

            Ok(cache_packer.pack(entries)?)
        }).await?
    };

    let cached_blob = match context.check_checksums {
        true => package_cache.refetch_blob(locator.clone(), ".zip", fetch_archive).await?,
        false => package_cache.ensure_blob(locator.clone(), ".zip", fetch_archive).await?,
    }.into_info();

    Ok(FetchResult::new(package_data(cached_blob.path, cached_blob.checksum)))
}
