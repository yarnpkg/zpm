//! Extraction straight from the archives of the cache.

use std::{fs::File, io::{self, Read, Write}, path::Path};

use zpm_formats::zip::ZipEntryLocation;

use crate::io::{DirCreator, copy_range, create_file, read_exact_at};

fn to_zpm_path(path: &Path) -> io::Result<zpm_utils::Path> {
    zpm_utils::Path::try_from(path)
        .map_err(|error| io::Error::new(io::ErrorKind::InvalidInput, error.to_string()))
}

fn other_error<E: std::fmt::Display>(error: E) -> io::Error {
    io::Error::other(error.to_string())
}

/// What Yarn does as of this writing (`fs_extract_archive`): reads the
/// whole archive, and writes each of its files.
pub fn extract_zip_with_read(archive: &Path, target: &Path) -> io::Result<()> {
    let target
        = to_zpm_path(target)?;

    let bytes
        = to_zpm_path(archive)?.fs_read().map_err(other_error)?;

    let entries
        = zpm_formats::zip::entries_from_zip(&bytes).map_err(other_error)?;

    for entry in entries {
        let target_path
            = target.with_join(&entry.name);

        target_path.fs_create_parent().map_err(other_error)?;

        target_path
            .fs_write(&entry.data).map_err(other_error)?
            .fs_set_mode(entry.mode).map_err(other_error)?;
    }

    Ok(())
}

pub fn read_entry_locations(archive: &Path) -> io::Result<Vec<ZipEntryLocation>> {
    zpm_formats::zip::read_zip_entry_locations(&to_zpm_path(archive)?)
        .map_err(other_error)
}

/// Copies the files out of the archive with `copy_file_range`: the data of
/// stored (uncompressed) entries never goes through userland.
pub fn extract_zip_with_copy_range(archive: &Path, target: &Path) -> io::Result<()> {
    let locations
        = read_entry_locations(archive)?;

    let file
        = File::open(archive)?;

    let mut dirs
        = DirCreator::new(target)?;

    for location in locations {
        let target_path
            = target.join(location.name.as_str());

        dirs.create_parent(&target_path)?;

        let mut output
            = create_file(&target_path, location.mode)?;

        if location.compression_method == 0 {
            copy_range(&file, location.data_offset, &output, location.compressed_size)?;
        } else {
            output.write_all(&read_entry_data(&file, &location)?)?;
        }
    }

    Ok(())
}

/// Reads the (uncompressed) data of an entry.
pub fn read_entry_data(file: &File, location: &ZipEntryLocation) -> io::Result<Vec<u8>> {
    let mut data
        = vec![0u8; location.compressed_size as usize];

    read_exact_at(file, &mut data, location.data_offset)?;

    match location.compression_method {
        0 => Ok(data),

        8 => {
            let mut inflated
                = Vec::with_capacity(location.uncompressed_size as usize);

            flate2::read::DeflateDecoder::new(&data[..])
                .read_to_end(&mut inflated)?;

            Ok(inflated)
        },

        method => Err(io::Error::new(io::ErrorKind::Unsupported, format!("Unsupported compression method {}", method))),
    }
}

/// The files of an archive, as (path, mode, data).
pub fn read_zip_files(archive: &Path) -> io::Result<Vec<(String, u32, Vec<u8>)>> {
    let file
        = File::open(archive)?;

    read_entry_locations(archive)?
        .into_iter()
        .map(|location| {
            let data = read_entry_data(&file, &location)?;
            Ok((location.name.as_str().to_string(), location.mode, data))
        })
        .collect()
}
