//! Makes archives out of the crates of git repositories. They hold what the
//! folder of the crate does, like those of the registry, except that the
//! manifest has what it inherits from its workspace: Cargo reads it from a
//! folder that only has this crate.

use itertools::Itertools;
use zpm_formats::Entry;
use zpm_primitives::{CargoGitReference, Locator, Reference};
use zpm_utils::{FromFileString, Path, ToFileString, ToHumanString};

use crate::{
    cargo::{
        git::{Checkout, check_approved, get_checkout, in_repository},
        manifest::{CARGO_MANIFEST_NAME, CargoManifests},
    },
    error::Error,
    install::{FetchResult, InstallContext},
};

use super::{PackageData, cargo::{CHECKSUM_FILE_NAME, package_data}};

/// Cargo wants it even for the crates that weren't published, which don't
/// have any checksum.
const CHECKSUM_FILE: &str = "{\"files\":{},\"package\":null}";

const ARCHIVE_EXTENSION: &str = ".zip";

pub fn try_fetch_locator_sync(context: &InstallContext<'_>, locator: &Locator, params: &CargoGitReference, is_mock_request: bool) -> Result<Option<FetchResult>, Error> {
    // Checked before anything else, as for the other git packages (cf
    // `fetchers::git`)
    check_approved(context, &params.source)?;

    let package_cache
        = context.package_cache
            .expect("The package cache is required for fetching crates");

    if is_mock_request {
        let archive_path
            = package_cache.key_path(locator, ARCHIVE_EXTENSION);

        return Ok(Some(FetchResult::new_mock(archive_path.clone(), archive_path)));
    }

    // Force the async path so that `--check-cache` gets the repository again
    if context.check_checksums {
        return Ok(None);
    }

    let cache_entry
        = package_cache.check_cache_entry(locator.clone(), ARCHIVE_EXTENSION)?;

    Ok(cache_entry.map(|cache_entry| FetchResult::new(package_data(cache_entry.path, cache_entry.checksum))))
}

pub async fn fetch_locator(context: &InstallContext<'_>, locator: &Locator, params: &CargoGitReference, is_mock_request: bool) -> Result<FetchResult, Error> {
    if let Some(result) = try_fetch_locator_sync(context, locator, params, is_mock_request)? {
        return Ok(result);
    }

    let package_cache
        = context.package_cache
            .expect("The package cache is required for fetching crates");

    let cache_packer
        = package_cache.packer();

    let fetch_archive = || async {
        let checkout
            = get_checkout(context, &params.source, &params.commit).await?;

        let locator
            = locator.clone();
        let params
            = params.clone();

        tokio::task::spawn_blocking(move || -> Result<Vec<u8>, Error> {
            let entries
                = list_entries(&checkout, &locator, &params)
                    .map_err(|err| in_repository(&params.source, err))?;

            Ok(cache_packer.pack(entries)?)
        }).await?
    };

    let cached_blob
        = package_cache.ensure_checked_blob(locator.clone(), ARCHIVE_EXTENSION, context.check_checksums, fetch_archive).await?;

    Ok(FetchResult::new(package_data(cached_blob.path, cached_blob.checksum)))
}

fn list_entries(checkout: &Checkout, locator: &Locator, params: &CargoGitReference) -> Result<Vec<Entry<'static>>, Error> {
    // Cargo takes any of them when there are several
    let (folder, _) = checkout.find_crates(&locator.ident)?.into_iter()
        .find(|(_, member)| member.package.version == params.version)
        .ok_or_else(|| Error::CrateVersionNotInRepository(locator.ident.to_file_string(), params.version.to_file_string()))?;

    // Cargo would have cloned them
    if let Some(submodule) = checkout.submodules().iter().find(|submodule| folder.contains(submodule)) {
        return Err(Error::CrateWithSubmodules(locator.ident.to_file_string(), submodule.clone()));
    }

    let manifest
        = CargoManifests::from_checkout(checkout)
            .read_standalone_manifest(&folder)?;

    let generated_files = [
        (CARGO_MANIFEST_NAME, manifest.into_bytes()),
        (CHECKSUM_FILE_NAME, CHECKSUM_FILE.as_bytes().to_vec()),
    ];

    let entries = checkout.files_in(&folder)
        .filter(|(path, _)| !generated_files.iter().any(|(name, _)| path.as_str() == *name))
        .map(|(path, file)| Entry {
            mode: if file.is_executable {0o755} else {0o644},
            data: file.data.to_vec().into(),
            ..Entry::new(path)
        })
        .collect::<Vec<_>>();

    let generated_entries = generated_files.into_iter()
        .map(|(name, data)| Ok(Entry {data: data.into(), ..Entry::new(Path::from_file_string(name)?)}))
        .collect::<Result<Vec<_>, Error>>()?;

    Ok(entries.into_iter().chain(generated_entries)
        .sorted_by(|a, b| a.name.cmp(&b.name))
        .collect())
}

/// The manifest of a crate, as its archive has it.
pub async fn fetch_manifest(context: &InstallContext<'_>, locator: &Locator) -> Result<String, Error> {
    let Reference::CargoGit(params) = &locator.reference else {
        return Err(Error::UnsupportedLocator(locator.clone()));
    };

    let PackageData::Zip {archive_path, ..} = fetch_locator(context, locator, params, false).await?.package_data else {
        unreachable!("Assertion failed: The crates should be in archives");
    };

    let archive
        = archive_path.fs_read_prealloc()?;

    let manifest
        = zpm_formats::zip::find_entry_from_zip(&archive, |name| name.as_str() == CARGO_MANIFEST_NAME)?
            .ok_or_else(|| Error::InvalidResolution(format!("The archive of {} doesn't have a manifest", locator.to_print_string())))?;

    Ok(String::from_utf8_lossy(&manifest.data).into_owned())
}

#[cfg(test)]
mod tests {
    use zpm_primitives::Ident;

    use super::*;

    #[test]
    fn it_should_archive_the_folder_of_a_crate_with_a_manifest_of_its_own() {
        let entry = |name: &str, mode: u32, data: &str| Entry {
            mode,
            data: data.as_bytes().to_vec().into(),
            ..Entry::new(Path::from_file_string(name).unwrap())
        };

        let tar = zpm_formats::tar::ToTar::to_tar(&vec![
            entry("repo-123/Cargo.toml", 0o644, "[workspace.package]\nversion = \"1.2.3\"\n"),
            entry("repo-123/README.md", 0o644, ""),
            entry("repo-123/foo/Cargo.toml", 0o644, "[package]\nname = \"foo\"\nversion.workspace = true\n"),
            entry("repo-123/foo/src/lib.rs", 0o644, "// foo"),
            entry("repo-123/foo/configure", 0o775, ""),
            entry("repo-123/foobar/Cargo.toml", 0o644, "[package]\nname = \"foobar\"\nversion = \"1.0.0\"\n"),
        ]);

        let params = CargoGitReference {
            source: zpm_primitives::CargoGitSource::from_file_string("git+https://example.org/repo").unwrap(),
            commit: "0123456789012345678901234567890123456789".to_string(),
            version: zpm_primitives::CargoVersion::from_file_string("1.2.3").unwrap(),
        };

        let locator
            = Locator::new(Ident::new("foo"), params.clone().into());

        let entries
            = list_entries(&Checkout::from_tar(&tar).unwrap(), &locator, &params).unwrap().into_iter()
                .map(|entry| (entry.name.to_file_string(), entry.mode, String::from_utf8(entry.data.into_owned()).unwrap()))
                .collect::<Vec<_>>();

        assert_eq!(entries, vec![
            (".cargo-checksum.json".to_string(), 0o644, "{\"files\":{},\"package\":null}".to_string()),
            ("Cargo.toml".to_string(), 0o644, "[package]\nname = \"foo\"\nversion = \"1.2.3\"\n".to_string()),
            ("configure".to_string(), 0o755, "".to_string()),
            ("src/lib.rs".to_string(), 0o644, "// foo".to_string()),
        ]);
    }
}
