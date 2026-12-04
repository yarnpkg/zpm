//! Stores keeping their index in SQLite: either the files themselves too
//! (`SqliteBlobs`), or only the index, the files being stored once per
//! content in a folder (`SqliteCas`, the layout of the pnpm 11+ store).

use std::{cell::RefCell, collections::HashMap, io, path::{Path, PathBuf}};

use rusqlite::{Connection, OpenFlags, params};

use crate::io::{DirCreator, create_file, write_file};

pub type Files = Vec<(String, u32, Vec<u8>)>;

fn to_io<E: std::fmt::Display>(error: E) -> io::Error {
    io::Error::other(error.to_string())
}

thread_local! {
    static CONNECTIONS: RefCell<HashMap<PathBuf, Connection>> = RefCell::new(HashMap::new());
}

/// Runs `f` with a read-only connection to the database, opened once per
/// thread (connections can't be shared between threads).
fn with_reader<T>(db: &Path, f: impl FnOnce(&Connection) -> io::Result<T>) -> io::Result<T> {
    CONNECTIONS.with(|connections| {
        let mut connections
            = connections.borrow_mut();

        if !connections.contains_key(db) {
            let connection
                = Connection::open_with_flags(db, OpenFlags::SQLITE_OPEN_READ_ONLY | OpenFlags::SQLITE_OPEN_NO_MUTEX)
                    .map_err(to_io)?;

            // Reads the pages through a memory mapping rather than copying
            // them into SQLite's page cache first
            connection.execute_batch("PRAGMA mmap_size = 4294967296;").map_err(to_io)?;

            connections.insert(db.to_path_buf(), connection);
        }

        f(&connections[db])
    })
}

fn open_writer(db: &Path, schema: &str) -> io::Result<Connection> {
    let connection
        = Connection::open(db).map_err(to_io)?;

    connection.execute_batch(&format!("PRAGMA journal_mode = WAL; PRAGMA synchronous = NORMAL; {}", schema))
        .map_err(to_io)?;

    Ok(connection)
}

pub struct SqliteBlobs {
    pub db: PathBuf,
}

impl SqliteBlobs {
    pub fn create(db: &Path, packages: &[(String, Files)]) -> io::Result<Self> {
        let mut connection = open_writer(db, "
            CREATE TABLE files (id INTEGER PRIMARY KEY, package TEXT NOT NULL, path TEXT NOT NULL, mode INTEGER NOT NULL, data BLOB NOT NULL);
            CREATE INDEX files_package ON files (package);
        ")?;

        let transaction
            = connection.transaction().map_err(to_io)?;

        {
            let mut insert = transaction.prepare("INSERT INTO files (package, path, mode, data) VALUES (?1, ?2, ?3, ?4)")
                .map_err(to_io)?;

            for (package, files) in packages {
                for (path, mode, data) in files {
                    insert.execute(params![package, path, mode, data]).map_err(to_io)?;
                }
            }
        }

        transaction.commit().map_err(to_io)?;

        Ok(SqliteBlobs {db: db.to_path_buf()})
    }

    pub fn materialize(&self, package: &str, target: &Path) -> io::Result<()> {
        with_reader(&self.db, |connection| {
            let mut dirs
                = DirCreator::new(target)?;

            let mut select = connection.prepare_cached("SELECT path, mode, data FROM files WHERE package = ?1")
                .map_err(to_io)?;

            let mut rows
                = select.query(params![package]).map_err(to_io)?;

            while let Some(row) = rows.next().map_err(to_io)? {
                let path: String = row.get(0).map_err(to_io)?;
                let mode: u32 = row.get(1).map_err(to_io)?;
                let data = row.get_ref(2).map_err(to_io)?.as_blob().map_err(to_io)?;

                let target_path
                    = target.join(&path);

                dirs.create_parent(&target_path)?;
                write_file(&target_path, mode, data)?;
            }

            Ok(())
        })
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CasImport {
    Copy,
    Hardlink,
}

pub struct SqliteCas {
    pub db: PathBuf,
    pub files: PathBuf,
}

impl SqliteCas {
    fn content_path(files: &Path, data: &[u8], mode: u32) -> PathBuf {
        let hash = blake2b_simd::Params::new()
            .hash_length(32)
            .hash(data);

        let hex
            = hex::encode(hash.as_bytes());

        // Like in pnpm's store, executables are stored apart, as hardlinks
        // share their permissions
        let suffix = if mode & 0o111 != 0 {"-exec"} else {""};

        files.join(&hex[..2]).join(format!("{}{}", &hex[2..], suffix))
    }

    pub fn create(db: &Path, files_root: &Path, packages: &[(String, Files)]) -> io::Result<Self> {
        use rayon::prelude::*;

        // The files are written in parallel, the index in one transaction
        let indexed = packages.par_iter()
            .map(|(package, files)| -> io::Result<Vec<(String, String, u32, String)>> {
                files.iter().map(|(path, mode, data)| {
                    let content_path
                        = Self::content_path(files_root, data, *mode);

                    if !content_path.exists() {
                        std::fs::create_dir_all(content_path.parent().unwrap())?;

                        // Several packages may hold the same file
                        let temp_path
                            = content_path.with_extension(format!("tmp{}", rayon::current_thread_index().unwrap_or(0)));

                        write_file(&temp_path, *mode, data)?;
                        std::fs::rename(&temp_path, &content_path)?;
                    }

                    Ok((package.clone(), path.clone(), *mode, content_path.to_string_lossy().into_owned()))
                }).collect()
            })
            .collect::<io::Result<Vec<_>>>()?;

        let mut connection = open_writer(db, "
            CREATE TABLE files (id INTEGER PRIMARY KEY, package TEXT NOT NULL, path TEXT NOT NULL, mode INTEGER NOT NULL, content TEXT NOT NULL);
            CREATE INDEX files_package ON files (package);
        ")?;

        let transaction
            = connection.transaction().map_err(to_io)?;

        {
            let mut insert = transaction.prepare("INSERT INTO files (package, path, mode, content) VALUES (?1, ?2, ?3, ?4)")
                .map_err(to_io)?;

            for (package, path, mode, content) in indexed.iter().flatten() {
                insert.execute(params![package, path, mode, content]).map_err(to_io)?;
            }
        }

        transaction.commit().map_err(to_io)?;

        Ok(SqliteCas {db: db.to_path_buf(), files: files_root.to_path_buf()})
    }

    pub fn materialize(&self, package: &str, target: &Path, import: CasImport) -> io::Result<()> {
        with_reader(&self.db, |connection| {
            let mut dirs
                = DirCreator::new(target)?;

            let mut select = connection.prepare_cached("SELECT path, mode, content FROM files WHERE package = ?1")
                .map_err(to_io)?;

            let mut rows
                = select.query(params![package]).map_err(to_io)?;

            while let Some(row) = rows.next().map_err(to_io)? {
                let path: String = row.get(0).map_err(to_io)?;
                let mode: u32 = row.get(1).map_err(to_io)?;
                let content: String = row.get(2).map_err(to_io)?;

                let target_path
                    = target.join(&path);

                dirs.create_parent(&target_path)?;

                match import {
                    CasImport::Copy => {
                        let input = std::fs::File::open(&content)?;
                        let output = create_file(&target_path, mode)?;
                        let len = input.metadata()?.len();
                        crate::io::copy_range(&input, 0, &output, len)?;
                    },

                    CasImport::Hardlink => {
                        std::fs::hard_link(&content, &target_path)?;
                    },
                }
            }

            Ok(())
        })
    }
}
