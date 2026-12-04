//! A single file per package: an index of its files, followed by their
//! data, which is copied out of it with `copy_file_range`.
//!
//! ```text
//! magic        8 bytes   "ZPMPACK\x01"
//! entry count  u32 LE
//! index size   u32 LE    (bytes, after the header)
//! index        per entry: data offset u64, data size u64, mode u32,
//!                         path length u16, path (UTF-8, `/`-separated)
//! data         the files; those of at least one block start on a block
//!              boundary, so that filesystems that can share blocks
//!              (Btrfs, XFS) can do it rather than copying them
//! ```

use std::{fs::File, io::{self, BufWriter, Write}, path::Path};

use crate::io::{DirCreator, copy_range, create_file, read_exact_at};

const MAGIC: &[u8; 8] = b"ZPMPACK\x01";
const HEADER_SIZE: usize = 16;
const BLOCK_SIZE: u64 = 4096;

pub struct PackEntry {
    pub path: String,
    pub mode: u32,
    pub offset: u64,
    pub size: u64,
}

/// Writes a pack holding the given files.
pub fn write_pack<'a>(target: &Path, files: &[(String, u32, &'a [u8])]) -> io::Result<()> {
    let index_size: usize = files.iter()
        .map(|(path, _, _)| 8 + 8 + 4 + 2 + path.len())
        .sum();

    let mut position
        = (HEADER_SIZE + index_size) as u64;

    let mut offsets
        = Vec::with_capacity(files.len());

    for (_, _, data) in files {
        let size
            = data.len() as u64;

        if size >= BLOCK_SIZE {
            position = position.next_multiple_of(BLOCK_SIZE);
        }

        offsets.push(position);
        position += size;
    }

    let mut writer
        = BufWriter::with_capacity(1 << 20, File::create(target)?);

    writer.write_all(MAGIC)?;
    writer.write_all(&(files.len() as u32).to_le_bytes())?;
    writer.write_all(&(index_size as u32).to_le_bytes())?;

    for ((path, mode, data), offset) in files.iter().zip(&offsets) {
        let path_len = u16::try_from(path.len())
            .map_err(|_| io::Error::new(io::ErrorKind::InvalidInput, "Path too long"))?;

        writer.write_all(&offset.to_le_bytes())?;
        writer.write_all(&(data.len() as u64).to_le_bytes())?;
        writer.write_all(&mode.to_le_bytes())?;
        writer.write_all(&path_len.to_le_bytes())?;
        writer.write_all(path.as_bytes())?;
    }

    let mut written
        = (HEADER_SIZE + index_size) as u64;

    for ((_, _, data), offset) in files.iter().zip(&offsets) {
        if *offset > written {
            writer.write_all(&vec![0u8; (*offset - written) as usize])?;
        }

        writer.write_all(data)?;
        written = offset + data.len() as u64;
    }

    writer.flush()
}

pub fn read_pack_index(file: &File) -> io::Result<Vec<PackEntry>> {
    let invalid
        = || io::Error::new(io::ErrorKind::InvalidData, "Invalid pack");

    let mut header
        = [0u8; HEADER_SIZE];

    read_exact_at(file, &mut header, 0)?;

    if &header[0..8] != MAGIC {
        return Err(invalid());
    }

    let count
        = u32::from_le_bytes(header[8..12].try_into().unwrap()) as usize;
    let index_size
        = u32::from_le_bytes(header[12..16].try_into().unwrap()) as usize;

    let mut index
        = vec![0u8; index_size];

    read_exact_at(file, &mut index, HEADER_SIZE as u64)?;

    let mut entries
        = Vec::with_capacity(count);

    let mut cursor
        = 0;

    for _ in 0..count {
        let fixed
            = index.get(cursor..cursor + 22).ok_or_else(invalid)?;

        let offset = u64::from_le_bytes(fixed[0..8].try_into().unwrap());
        let size = u64::from_le_bytes(fixed[8..16].try_into().unwrap());
        let mode = u32::from_le_bytes(fixed[16..20].try_into().unwrap());
        let path_len = u16::from_le_bytes(fixed[20..22].try_into().unwrap()) as usize;

        let path_bytes
            = index.get(cursor + 22..cursor + 22 + path_len).ok_or_else(invalid)?;
        let path
            = std::str::from_utf8(path_bytes).map_err(|_| invalid())?;

        if path.starts_with('/') || path.split('/').any(|segment| segment == "..") {
            return Err(invalid());
        }

        entries.push(PackEntry {path: path.to_string(), mode, offset, size});
        cursor += 22 + path_len;
    }

    Ok(entries)
}

/// Copies the files of a pack into `target`.
pub fn materialize_pack(pack: &Path, target: &Path) -> io::Result<()> {
    let file
        = File::open(pack)?;

    let entries
        = read_pack_index(&file)?;

    let mut dirs
        = DirCreator::new(target)?;

    for entry in entries {
        let target_path
            = target.join(&entry.path);

        dirs.create_parent(&target_path)?;

        let output
            = create_file(&target_path, entry.mode)?;

        copy_range(&file, entry.offset, &output, entry.size)?;
    }

    Ok(())
}

#[cfg(test)]
mod tests {
    use std::fs::File;

    use super::{materialize_pack, read_pack_index, write_pack, BLOCK_SIZE};

    fn temp_dir(name: &str) -> std::path::PathBuf {
        let path = std::env::temp_dir().join(format!("zpm-file-index-{}-{}", name, std::process::id()));
        let _ = std::fs::remove_dir_all(&path);
        std::fs::create_dir_all(&path).unwrap();
        path
    }

    fn sample_files() -> Vec<(String, u32, Vec<u8>)> {
        vec![
            ("package.json".to_string(), 0o644, br#"{"name": "pkg"}"#.to_vec()),
            ("bin/cli.js".to_string(), 0o755, b"#!/usr/bin/env node\n".to_vec()),
            ("lib/empty.js".to_string(), 0o664, Vec::new()),
            ("lib/large.node".to_string(), 0o755, (0..3 * BLOCK_SIZE + 17).map(|i| (i % 251) as u8).collect()),
            ("lib/private.js".to_string(), 0o600, b"secret".to_vec()),
        ]
    }

    fn write_sample(path: &std::path::Path) -> Vec<(String, u32, Vec<u8>)> {
        let files = sample_files();

        let borrowed = files.iter()
            .map(|(path, mode, data)| (path.clone(), *mode, &data[..]))
            .collect::<Vec<_>>();

        write_pack(path, &borrowed).unwrap();
        files
    }

    #[test]
    fn it_reads_back_the_index() {
        let dir = temp_dir("index");
        let pack = dir.join("pkg.pack");
        let files = write_sample(&pack);

        let entries = read_pack_index(&File::open(&pack).unwrap()).unwrap();

        assert_eq!(entries.iter().map(|entry| (entry.path.clone(), entry.mode, entry.size)).collect::<Vec<_>>(),
            files.iter().map(|(path, mode, data)| (path.clone(), *mode, data.len() as u64)).collect::<Vec<_>>());

        // The files of a block or more are block-aligned, so that they can
        // share their blocks with the copies
        for entry in &entries {
            if entry.size >= BLOCK_SIZE {
                assert_eq!(entry.offset % BLOCK_SIZE, 0);
            }
        }

        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn it_materializes_the_files() {
        let dir = temp_dir("materialize");
        let pack = dir.join("pkg.pack");
        let files = write_sample(&pack);

        let target = dir.join("out");
        materialize_pack(&pack, &target).unwrap();

        for (path, mode, data) in &files {
            assert_eq!(&std::fs::read(target.join(path)).unwrap(), data);

            #[cfg(unix)]
            {
                use std::os::unix::fs::PermissionsExt;
                assert_eq!(std::fs::metadata(target.join(path)).unwrap().permissions().mode() & 0o777, *mode);
            }

            #[cfg(not(unix))]
            let _ = mode;
        }

        // Materializing again overwrites the files
        std::fs::write(target.join("package.json"), b"modified").unwrap();
        materialize_pack(&pack, &target).unwrap();
        assert_eq!(std::fs::read(target.join("package.json")).unwrap(), files[0].2);

        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn it_rejects_invalid_packs() {
        let dir = temp_dir("invalid");

        let bad_magic = dir.join("bad-magic.pack");
        std::fs::write(&bad_magic, b"PK\x03\x04 definitely not a pack").unwrap();
        assert!(materialize_pack(&bad_magic, &dir.join("out")).is_err());

        let truncated = dir.join("truncated.pack");
        write_sample(&truncated);
        let len = std::fs::metadata(&truncated).unwrap().len();
        File::options().write(true).open(&truncated).unwrap().set_len(len - 10).unwrap();
        assert!(materialize_pack(&truncated, &dir.join("out")).is_err());

        for path in ["../escape.js", "/absolute.js", "lib/../../escape.js"] {
            let escaping = dir.join("escaping.pack");
            write_pack(&escaping, &[(path.to_string(), 0o644, &b"data"[..])]).unwrap();
            assert!(read_pack_index(&File::open(&escaping).unwrap()).is_err(), "{} should be rejected", path);
        }

        std::fs::remove_dir_all(&dir).unwrap();
    }
}
