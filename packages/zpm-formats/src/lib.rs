use std::borrow::Cow;

use libdeflater::{CompressionLvl, Compressor};
use zpm_utils::{FromFileString, impl_file_string_from_str, metadata_is_executable, Path, ToFileString, ToHumanString};

pub(crate) mod zip_structs;

pub mod error;
pub mod iter_ext;
pub mod tar_iter;
pub mod tar;
pub mod zip_iter;
pub mod zip;

pub use error::Error;

/// Compresses `input` as a raw DEFLATE stream at `level`. We use
/// libdeflate (not flate2's `zlib-rs` backend) because zlib-rs's
/// per-arch SIMD paths produce bit-different — still valid — output
/// on x86_64 vs aarch64. The cache packer hashes the resulting zip,
/// so drift would surface as lockfile checksum mismatches under
/// `--refresh-lockfile` in hardened-mode CI.
pub(crate) fn deflate_compress(input: &[u8], level: usize) -> Vec<u8> {
    let mut compressor
        = Compressor::new(CompressionLvl::new(level as i32).expect("compression level out of range"));

    let bound
        = compressor.deflate_compress_bound(input.len());

    let mut out = vec![0u8; bound];
    let n = compressor.deflate_compress(input, &mut out)
        .expect("output buffer sized via deflate_compress_bound");

    out.truncate(n);
    out
}

pub(crate) fn gzip_compress(input: &[u8], level: usize) -> Vec<u8> {
    let mut compressor
        = Compressor::new(CompressionLvl::new(level as i32).expect("compression level out of range"));

    let bound
        = compressor.gzip_compress_bound(input.len());

    let mut out = vec![0u8; bound];
    let n = compressor.gzip_compress(input, &mut out)
        .expect("output buffer sized via gzip_compress_bound");

    out.truncate(n);
    out
}

#[derive(Debug, PartialEq, Eq, Clone, Copy)]
pub enum CompressionAlgorithm {
    Deflate(usize),
}

impl FromFileString for CompressionAlgorithm {
    type Error = Error;

    fn from_file_string(src: &str) -> Result<Self, Self::Error> {
        if src == "mixed" {
            return Err(Error::MixedValueDeprecated);
        }

        let level
            = src.parse::<usize>()
                .map_err(|_| Error::InvalidCompressionLevel)?;

        if level > 9 {
            return Err(Error::InvalidCompressionLevel);
        }

        Ok(CompressionAlgorithm::Deflate(level))
    }
}

impl ToFileString for CompressionAlgorithm {
    fn to_file_string(&self) -> String {
        match self {
            CompressionAlgorithm::Deflate(level) => level.to_string(),
        }
    }
}

impl ToHumanString for CompressionAlgorithm {
    fn to_print_string(&self) -> String {
        match self {
            CompressionAlgorithm::Deflate(level) => level.to_string(),
        }
    }
}

impl<'de> serde::Deserialize<'de> for CompressionAlgorithm {
    fn deserialize<D>(deserializer: D) -> Result<Self, D::Error> where D: serde::Deserializer<'de> {
        let s
            = usize::deserialize(deserializer)?;

        Ok(CompressionAlgorithm::Deflate(s))
    }
}

impl serde::Serialize for CompressionAlgorithm {
    fn serialize<S>(&self, serializer: S) -> Result<S::Ok, S::Error> where S: serde::Serializer {
        match self {
            CompressionAlgorithm::Deflate(level)
                => serializer.serialize_u32(*level as u32),
        }
    }
}

impl_file_string_from_str!(CompressionAlgorithm);

#[derive(Debug, PartialEq, Eq, Clone)]
pub struct Compression<'a> {
    pub data: Cow<'a, [u8]>,
    pub algorithm: CompressionAlgorithm,
}

#[derive(Debug, PartialEq, Eq, Clone)]
pub struct Entry<'a> {
    pub name: Path,
    pub mode: u32,
    pub crc: u32,
    pub data: Cow<'a, [u8]>,
    pub compression: Option<Compression<'a>>,
}

impl<'a> Entry<'a> {
    pub fn new(name: Path) -> Self {
        Entry {
            name,
            mode: 0o644,
            crc: 0,
            data: Cow::Borrowed(b""),
            compression: None,
        }
    }

    pub fn new_file(name: Path, data: Cow<'a, [u8]>) -> Self {
        Entry {
            name,
            mode: 0o644,
            crc: 0,
            data,
            compression: None,
        }
    }

    /// The entry, once it doesn't need the archive it was read from.
    pub fn into_owned(self) -> Entry<'static> {
        Entry {
            name: self.name,
            mode: self.mode,
            crc: self.crc,
            data: Cow::Owned(self.data.into_owned()),
            compression: self.compression.map(|compression| Compression {
                data: Cow::Owned(compression.data.into_owned()),
                algorithm: compression.algorithm,
            }),
        }
    }

    pub fn compress_in_place(&mut self, algorithm: CompressionAlgorithm) {
        let compressed_data = match algorithm {
            CompressionAlgorithm::Deflate(level) => {
                deflate_compress(&self.data, level)
            },
        };

        self.compression = Some(Compression {
            data: Cow::Owned(compressed_data),
            algorithm,
        });
    }
}

pub fn entries_to_disk<'a>(entries: &[Entry<'a>], base: &Path) -> Result<(), Error> {
    for entry in entries {
        base.with_join(&entry.name)
            .fs_create_parent()?
            .fs_change(&entry.data, entry.mode & 0o111 == 0o111)?;
    }

    Ok(())
}

pub fn entries_from_folder<'a>(path: &Path) -> Result<Vec<Entry<'a>>, Error> {
    let base = path.clone();
    let mut entries = vec![];
    let mut process_queue = vec![path.clone()];

    while let Some(path) = process_queue.pop() {
        let listing = path.fs_read_dir()?;

        for entry in listing {
            let entry = entry?;
            let entry_path = Path::try_from(entry.path())?;

            if entry_path.fs_is_dir() {
                process_queue.push(entry_path);
                continue;
            }

            let rel_path = entry_path.relative_to(&base)
                .map_err(zpm_utils::PathError::from)?;
            let data = entry_path.fs_read()?;
            let metadata = entry_path.fs_metadata()?;

            let is_exec = metadata_is_executable(&metadata);
            let mode = if is_exec { 0o755 } else { 0o644 };

            entries.push(Entry {
                name: rel_path,
                mode,
                crc: 0,
                data: Cow::Owned(data),
                compression: None,
            });
        }
    }

    Ok(entries)
}

pub fn entries_from_files<'a>(base: &Path, files: &[Path]) -> Result<Vec<Entry<'a>>, Error> {
    let mut entries = vec![];

    for rel_path in files {
        let abs_path = base
            .with_join(rel_path);

        let data = abs_path.fs_read()?;
        let metadata = abs_path.fs_metadata()?;

        let is_exec = metadata_is_executable(&metadata);
        let mode = if is_exec { 0o755 } else { 0o644 };

        entries.push(Entry {
            name: rel_path.clone(),
            mode,
            crc: 0,
            data: Cow::Owned(data),
            compression: None,
        });
    }

    Ok(entries)
}

/// Finds two entries whose paths, or the paths of the folders leading to
/// them, only differ by case. Such archives aren't portable: extracted on
/// a case-insensitive filesystem (the default on macOS and Windows), the
/// files of one overwrite the other, and the content of the folders gets
/// merged.
pub fn find_case_conflict(entries: &[Entry<'_>]) -> Option<(Path, Path)> {
    let mut paths_by_key
        = std::collections::HashMap::<String, Path>::new();

    for entry in entries {
        // From the entry up to its top-level folder; once a path is known
        // as is, so are the folders leading to it.
        for path in entry.name.iter_path().rev() {
            match paths_by_key.entry(path.as_str().to_lowercase()) {
                std::collections::hash_map::Entry::Occupied(occupied) => {
                    if occupied.get() != &path {
                        return Some((occupied.get().clone(), path));
                    }

                    break;
                },

                std::collections::hash_map::Entry::Vacant(vacant) => {
                    vacant.insert(path);
                },
            }
        }
    }

    None
}

#[cfg(test)]
mod tests {
    use std::{borrow::Cow, str::FromStr};

    use zpm_utils::Path;

    use crate::{find_case_conflict, Entry};

    fn entries(names: &[&str]) -> Vec<Entry<'static>> {
        names.iter()
            .map(|name| Entry::new_file(Path::from_str(name).unwrap(), Cow::Borrowed(b"")))
            .collect()
    }

    fn conflict(names: &[&str]) -> Option<(String, String)> {
        find_case_conflict(&entries(names))
            .map(|(first, second)| (first.as_str().to_string(), second.as_str().to_string()))
    }

    #[test]
    fn accepts_distinct_paths() {
        assert_eq!(conflict(&["package.json", "lib/a.js", "lib/b.js", "lib/sub/c.js", "README.md"]), None);
    }

    #[test]
    fn detects_files_only_differing_by_case() {
        assert_eq!(conflict(&["README.md", "lib/a.js", "readme.md"]), Some(("README.md".to_string(), "readme.md".to_string())));
    }

    #[test]
    fn detects_folders_only_differing_by_case() {
        assert_eq!(conflict(&["lib/a.js", "lib/b.js", "Lib/c.js"]), Some(("lib".to_string(), "Lib".to_string())));
        assert_eq!(conflict(&["src/lib/a.js", "src/Lib/b.js"]), Some(("src/lib".to_string(), "src/Lib".to_string())));
    }

    #[test]
    fn detects_files_conflicting_with_folders() {
        assert_eq!(conflict(&["lib", "LIB/a.js"]), Some(("lib".to_string(), "LIB".to_string())));
    }

    #[test]
    fn folds_non_ascii_letters() {
        assert_eq!(conflict(&["Éa.js", "éa.js"]), Some(("Éa.js".to_string(), "éa.js".to_string())));
    }
}
