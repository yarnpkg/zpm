//! Compares the ways to store the files of packages, by how long it takes
//! to write a set of packages into a fresh folder from each of them (what
//! unplugging packages does on each install of a fresh clone), how long it
//! takes to build each store, and how much space it takes.
//!
//! ```text
//! cargo run -r -p zpm-file-index --features bench --bin file-index-bench -- \
//!     --archives <folder of .zip archives, or file listing them> \
//!     [--work <folder>] [--runs 10] [--threads <n>] [--only <name,...>] [--verbose]
//! ```

use std::{fs, io, path::{Path, PathBuf}, time::{Duration, Instant}};

use rayon::prelude::*;

use zpm_file_index::{pack, sqlite, tree, zip};

struct Package {
    key: String,
    archive: PathBuf,
    files: sqlite::Files,
}

struct Options {
    archives: PathBuf,
    work: PathBuf,
    runs: usize,
    threads: Option<usize>,
    only: Option<Vec<String>>,
    verbose: bool,
}

fn parse_options() -> Options {
    let mut args = std::env::args().skip(1);

    let mut archives = None;
    let mut work = std::env::temp_dir().join("zpm-file-index-bench");
    let mut runs = 10;
    let mut threads = None;
    let mut only = None;
    let mut verbose = false;

    while let Some(arg) = args.next() {
        let mut value = || args.next().unwrap_or_else(|| panic!("Missing value for {}", arg));

        match arg.as_str() {
            "--archives" => archives = Some(PathBuf::from(value())),
            "--work" => work = PathBuf::from(value()),
            "--runs" => runs = value().parse().expect("Invalid --runs"),
            "--threads" => threads = Some(value().parse().expect("Invalid --threads")),
            "--only" => only = Some(value().split(',').map(str::to_string).collect()),
            "--verbose" => verbose = true,
            _ => panic!("Unknown argument {}", arg),
        }
    }

    Options {
        archives: archives.expect("--archives is required"),
        work,
        runs,
        threads,
        only,
        verbose,
    }
}

fn list_archives(source: &Path) -> io::Result<Vec<PathBuf>> {
    let mut archives = if source.is_dir() {
        fs::read_dir(source)?
            .map(|entry| entry.map(|entry| entry.path()))
            .collect::<io::Result<Vec<_>>>()?
            .into_iter()
            .filter(|path| path.extension().is_some_and(|extension| extension == "zip"))
            .collect::<Vec<_>>()
    } else {
        fs::read_to_string(source)?
            .lines()
            .filter(|line| !line.trim().is_empty())
            .map(PathBuf::from)
            .collect()
    };

    archives.sort();
    Ok(archives)
}

/// The space the files of a folder take on disk (hardlinks counted once).
fn disk_usage(path: &Path) -> u64 {
    #[cfg(unix)]
    {
        use std::{collections::HashSet, os::unix::fs::MetadataExt};

        fn walk(path: &Path, seen: &mut HashSet<(u64, u64)>) -> u64 {
            let Ok(metadata) = fs::symlink_metadata(path) else {
                return 0;
            };

            let own = if seen.insert((metadata.dev(), metadata.ino())) {
                metadata.blocks() * 512
            } else {
                0
            };

            if !metadata.is_dir() {
                return own;
            }

            own + fs::read_dir(path).map(|entries| {
                entries.filter_map(Result::ok).map(|entry| walk(&entry.path(), seen)).sum()
            }).unwrap_or(0)
        }

        walk(path, &mut HashSet::new())
    }

    #[cfg(not(unix))]
    {
        fn walk(path: &Path) -> u64 {
            let Ok(metadata) = fs::symlink_metadata(path) else {
                return 0;
            };

            if !metadata.is_dir() {
                return metadata.len();
            }

            fs::read_dir(path).map(|entries| {
                entries.filter_map(Result::ok).map(|entry| walk(&entry.path())).sum()
            }).unwrap_or(0)
        }

        walk(path)
    }
}

fn sync() {
    #[cfg(unix)]
    unsafe {
        libc::sync();
    }
}

/// Checks that a package was written as expected.
fn verify(package: &Package, target: &Path) -> io::Result<()> {
    let mut expected = package.files.iter()
        .map(|(path, _, _)| path.clone())
        .collect::<Vec<_>>();

    let mut found = Vec::new();

    fn walk(root: &Path, path: &Path, found: &mut Vec<String>) -> io::Result<()> {
        for entry in fs::read_dir(path)? {
            let entry = entry?;

            if entry.file_type()?.is_dir() {
                walk(root, &entry.path(), found)?;
            } else {
                found.push(entry.path().strip_prefix(root).unwrap().to_string_lossy().replace('\\', "/"));
            }
        }

        Ok(())
    }

    walk(target, target, &mut found)?;

    expected.sort();
    found.sort();

    if expected != found {
        return Err(io::Error::other(format!("{}: the files don't match", package.key)));
    }

    for (path, mode, data) in &package.files {
        let target_path = target.join(path);

        if fs::read(&target_path)? != *data {
            return Err(io::Error::other(format!("{}: {} has different contents", package.key, path)));
        }

        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;

            let found_mode = fs::metadata(&target_path)?.permissions().mode() & 0o111 != 0;
            if found_mode != (mode & 0o111 != 0) {
                return Err(io::Error::other(format!("{}: {} has different permissions", package.key, path)));
            }
        }

        #[cfg(not(unix))]
        let _ = mode;
    }

    Ok(())
}

struct Store {
    name: &'static str,
    description: &'static str,
    build: Box<dyn Fn(&Path, &[Package]) -> io::Result<Box<dyn Fn(&Package, &Path) -> io::Result<()> + Sync>>>,
}

fn stores() -> Vec<Store> {
    let mut stores: Vec<Store> = vec![
        Store {
            name: "zip-read",
            description: "the cache archives, read and written (Yarn today)",
            build: Box::new(|_, _| Ok(Box::new(|package: &Package, target: &Path| {
                zip::extract_zip_with_read(&package.archive, target)
            }))),
        },
        Store {
            name: "zip-copy-range",
            description: "the cache archives, copy_file_range",
            build: Box::new(|_, _| Ok(Box::new(|package: &Package, target: &Path| {
                zip::extract_zip_with_copy_range(&package.archive, target)
            }))),
        },
        Store {
            name: "pack",
            description: "one file per package (index + aligned data), copy_file_range",
            build: Box::new(|root, packages| {
                fs::create_dir_all(root)?;

                packages.par_iter().try_for_each(|package| {
                    let files = package.files.iter()
                        .map(|(path, mode, data)| (path.clone(), *mode, &data[..]))
                        .collect::<Vec<_>>();

                    pack::write_pack(&root.join(format!("{}.pack", package.key)), &files)
                })?;

                let root = root.to_path_buf();

                Ok(Box::new(move |package: &Package, target: &Path| {
                    pack::materialize_pack(&root.join(format!("{}.pack", package.key)), target)
                }))
            }),
        },
    ];

    let folder_imports: Vec<(&'static str, &'static str, tree::TreeImport)> = vec![
        ("folder-copy", "one folder per package, copy (copy_file_range)", tree::TreeImport::Copy),
        ("folder-hardlink", "one folder per package, hardlinks", tree::TreeImport::Hardlink),
        #[cfg(target_os = "linux")]
        ("folder-reflink", "one folder per package, FICLONE (Btrfs, XFS)", tree::TreeImport::Reflink),
        #[cfg(target_os = "macos")]
        ("folder-clone", "one folder per package, one clonefile per package (APFS)", tree::TreeImport::CloneFolder),
    ];

    for (name, description, import) in folder_imports {
        stores.push(Store {
            name,
            description,
            build: Box::new(move |root, packages| {
                packages.par_iter().try_for_each(|package| {
                    let files = package.files.iter()
                        .map(|(path, mode, data)| (path.clone(), *mode, &data[..]))
                        .collect::<Vec<_>>();

                    tree::write_tree(&root.join(&package.key), &files)
                })?;

                let root = root.to_path_buf();

                Ok(Box::new(move |package: &Package, target: &Path| {
                    tree::materialize_tree(&root.join(&package.key), target, import)
                }))
            }),
        });
    }

    stores.push(Store {
        name: "sqlite-blobs",
        description: "SQLite, files stored in the database",
        build: Box::new(|root, packages| {
            fs::create_dir_all(root)?;

            let pairs = packages.iter()
                .map(|package| (package.key.clone(), package.files.clone()))
                .collect::<Vec<_>>();

            let store = sqlite::SqliteBlobs::create(&root.join("index.db"), &pairs)?;

            Ok(Box::new(move |package: &Package, target: &Path| {
                store.materialize(&package.key, target)
            }))
        }),
    });

    for (name, description, import) in [
        ("sqlite-cas-copy", "SQLite index, content-addressed files, copy_file_range (pnpm's layout)", sqlite::CasImport::Copy),
        ("sqlite-cas-hardlink", "SQLite index, content-addressed files, hardlinks (pnpm's default)", sqlite::CasImport::Hardlink),
    ] {
        stores.push(Store {
            name,
            description,
            build: Box::new(move |root, packages| {
                fs::create_dir_all(root)?;

                let pairs = packages.iter()
                    .map(|package| (package.key.clone(), package.files.clone()))
                    .collect::<Vec<_>>();

                let store = sqlite::SqliteCas::create(&root.join("index.db"), &root.join("files"), &pairs)?;

                Ok(Box::new(move |package: &Package, target: &Path| {
                    store.materialize(&package.key, target, import)
                }))
            }),
        });
    }

    stores
}

fn stats(durations: &[Duration]) -> (f64, f64, f64) {
    let values = durations.iter().map(|duration| duration.as_secs_f64() * 1000.0).collect::<Vec<_>>();

    let mean = values.iter().sum::<f64>() / values.len() as f64;
    let variance = values.iter().map(|value| (value - mean).powi(2)).sum::<f64>() / values.len().max(2).saturating_sub(1) as f64;
    let min = values.iter().copied().fold(f64::INFINITY, f64::min);

    (mean, variance.sqrt(), min)
}

fn human_size(bytes: u64) -> String {
    format!("{:.1} MB", bytes as f64 / 1e6)
}

fn main() -> io::Result<()> {
    let options = parse_options();

    if let Some(threads) = options.threads {
        rayon::ThreadPoolBuilder::new().num_threads(threads).build_global().unwrap();
    }

    let archives = list_archives(&options.archives)?;

    let packages = archives.par_iter().map(|archive| -> io::Result<Package> {
        let key = archive.file_stem().unwrap().to_string_lossy().into_owned();
        let files = zip::read_zip_files(archive)?;

        Ok(Package {key, archive: archive.clone(), files})
    }).collect::<io::Result<Vec<_>>>()?;

    let file_count: usize = packages.iter().map(|package| package.files.len()).sum();
    let byte_count: u64 = packages.iter().flat_map(|package| &package.files).map(|(_, _, data)| data.len() as u64).sum();
    let archive_size: u64 = packages.iter().map(|package| disk_usage(&package.archive)).sum();

    println!("{} packages, {} files, {} of file contents ({} of archives), {} threads, {} runs",
        packages.len(), file_count, human_size(byte_count), human_size(archive_size), rayon::current_num_threads(), options.runs);
    println!();

    if options.work.exists() {
        fs::remove_dir_all(&options.work)?;
    }

    println!("| Store | Write packages (mean ± σ) | Min | Build store | Store size |");
    println!("|---|---|---|---|---|");

    for store in stores() {
        if options.only.as_ref().is_some_and(|only| !only.iter().any(|name| name == store.name)) {
            continue;
        }

        let root = options.work.join(store.name).join("store");

        sync();

        let build_start = Instant::now();
        let materialize = match (store.build)(&root, &packages) {
            Ok(materialize) => materialize,
            Err(error) => {
                println!("| `{}` | build failed: {} | | | |", store.name, error);
                continue;
            },
        };
        let build_time = build_start.elapsed();

        let store_size = if root.exists() {disk_usage(&root)} else {archive_size};

        let mut durations = Vec::with_capacity(options.runs);
        let mut failure = None;

        for run in 0..options.runs {
            let target = options.work.join(store.name).join(format!("run-{}", run));

            sync();

            let start = Instant::now();
            let result = packages.par_iter().try_for_each(|package| {
                materialize(package, &target.join(&package.key))
            });
            let elapsed = start.elapsed();

            if let Err(error) = result {
                failure = Some(error);
                break;
            }

            if run == 0 {
                if let Err(error) = packages.par_iter().try_for_each(|package| verify(package, &target.join(&package.key))) {
                    failure = Some(error);
                    break;
                }
            }

            if options.verbose {
                eprintln!("{} run {}: {:.1} ms", store.name, run, elapsed.as_secs_f64() * 1000.0);
            }

            durations.push(elapsed);
        }

        // The runs are only removed now, as removing files while the next
        // run writes others would slow it down
        let _ = fs::remove_dir_all(options.work.join(store.name));
        sync();

        if let Some(error) = failure {
            if error.kind() == io::ErrorKind::Unsupported {
                println!("| `{}` | not supported by this filesystem | | | |", store.name);
            } else {
                println!("| `{}` | failed: {} | | | |", store.name, error);
            }

            continue;
        }

        let (mean, stddev, min) = stats(&durations);
        let build = if store.name.starts_with("zip-") {"(the cache)".to_string()} else {format!("{:.0} ms", build_time.as_secs_f64() * 1000.0)};

        println!("| `{}` | {:.1} ms ± {:.1} | {:.1} ms | {} | {} |", store.name, mean, stddev, min, build, human_size(store_size));
    }

    println!();

    for store in stores() {
        println!("- `{}`: {}", store.name, store.description);
    }

    Ok(())
}
