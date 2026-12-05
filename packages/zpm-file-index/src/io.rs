//! The filesystem operations the stores are built from.

use std::{collections::HashSet, fs::File, io::{self, Write}, path::{Path, PathBuf}};

/// Creates the folders of the files of a package, each only once.
pub struct DirCreator {
    created: HashSet<PathBuf>,
}

impl DirCreator {
    pub fn new(root: &Path) -> io::Result<Self> {
        std::fs::create_dir_all(root)?;

        let mut created
            = HashSet::new();

        created.insert(root.to_path_buf());

        Ok(DirCreator {created})
    }

    pub fn create_parent(&mut self, path: &Path) -> io::Result<()> {
        let Some(parent) = path.parent() else {
            return Ok(());
        };

        if self.created.contains(parent) {
            return Ok(());
        }

        std::fs::create_dir_all(parent)?;

        let mut current = Some(parent);
        while let Some(path) = current {
            if !self.created.insert(path.to_path_buf()) {
                break;
            }

            current = path.parent();
        }

        Ok(())
    }
}

/// Creates a file with the given permissions. They're set explicitly once
/// the file is open, as the process umask applies when creating it (just
/// as Yarn sets them after extracting each file).
pub fn create_file(path: &Path, mode: u32) -> io::Result<File> {
    let mut options
        = std::fs::OpenOptions::new();

    options
        .write(true)
        .create(true)
        .truncate(true);

    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.mode(mode & 0o777);
    }

    let file
        = options.open(path)?;

    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        file.set_permissions(std::fs::Permissions::from_mode(mode & 0o7777))?;
    }

    #[cfg(not(unix))]
    let _ = mode;

    Ok(file)
}

pub fn write_file(path: &Path, mode: u32, data: &[u8]) -> io::Result<()> {
    create_file(path, mode)?
        .write_all(data)
}

/// Copies `len` bytes from `source` (starting at `offset`) to the current
/// position of `target`. On Linux this is `copy_file_range`, which copies
/// in the kernel (and shares the blocks on filesystems that support it,
/// like Btrfs and XFS, when the offsets are block-aligned).
pub fn copy_range(source: &File, offset: u64, target: &File, len: u64) -> io::Result<()> {
    #[cfg(target_os = "linux")]
    {
        use std::os::fd::AsRawFd;

        let mut source_offset
            = offset as libc::loff_t;
        let mut remaining
            = len;

        while remaining > 0 {
            // Not `libc::copy_file_range`: with fat LTO, rustc may keep std's weak declaration of the
            // function, which static musl builds resolve to null (https://github.com/rust-lang/rust/issues/154439)
            let copied = unsafe {
                libc::syscall(libc::SYS_copy_file_range, source.as_raw_fd(), &mut source_offset as *mut libc::loff_t, target.as_raw_fd(), std::ptr::null_mut::<libc::loff_t>(), remaining as libc::size_t, 0 as libc::c_uint)
            };

            if copied < 0 {
                let error
                    = io::Error::last_os_error();

                return match error.raw_os_error() {
                    Some(libc::EXDEV | libc::ENOSYS | libc::EOPNOTSUPP | libc::EINVAL)
                        => copy_range_with_buffer(source, source_offset as u64, target, remaining),

                    _ => Err(error),
                };
            }

            if copied == 0 {
                return Err(io::Error::from(io::ErrorKind::UnexpectedEof));
            }

            remaining -= copied as u64;
        }

        Ok(())
    }

    #[cfg(not(target_os = "linux"))]
    {
        copy_range_with_buffer(source, offset, target, len)
    }
}

pub fn copy_range_with_buffer(source: &File, offset: u64, mut target: &File, len: u64) -> io::Result<()> {
    let mut buffer
        = vec![0u8; (len as usize).min(1 << 20)];

    let mut position
        = offset;
    let end
        = offset + len;

    while position < end {
        let chunk
            = ((end - position) as usize).min(buffer.len());

        read_exact_at(source, &mut buffer[..chunk], position)?;
        target.write_all(&buffer[..chunk])?;

        position += chunk as u64;
    }

    Ok(())
}

pub fn read_exact_at(file: &File, buffer: &mut [u8], offset: u64) -> io::Result<()> {
    #[cfg(unix)]
    {
        use std::os::unix::fs::FileExt;
        file.read_exact_at(buffer, offset)
    }

    #[cfg(windows)]
    {
        use std::os::windows::fs::FileExt;

        let mut read = 0;
        while read < buffer.len() {
            let n = file.seek_read(&mut buffer[read..], offset + read as u64)?;
            if n == 0 {
                return Err(io::Error::from(io::ErrorKind::UnexpectedEof));
            }
            read += n;
        }

        Ok(())
    }
}

/// Makes `target` share the blocks of `source` (`FICLONE`), on the
/// filesystems that support it (Btrfs, XFS, bcachefs).
#[cfg(target_os = "linux")]
pub fn reflink(source: &File, target: &File) -> io::Result<()> {
    use std::os::fd::AsRawFd;

    const FICLONE: libc::c_ulong = 0x40049409;

    if unsafe {libc::ioctl(target.as_raw_fd(), FICLONE as _, source.as_raw_fd())} != 0 {
        return Err(io::Error::last_os_error());
    }

    Ok(())
}

/// Clones a file or a whole folder (`clonefile`), on APFS.
#[cfg(target_os = "macos")]
pub fn clonefile(source: &Path, target: &Path) -> io::Result<()> {
    use std::os::unix::ffi::OsStrExt;

    let source = std::ffi::CString::new(source.as_os_str().as_bytes())?;
    let target = std::ffi::CString::new(target.as_os_str().as_bytes())?;

    if unsafe {libc::clonefile(source.as_ptr(), target.as_ptr(), 0)} != 0 {
        return Err(io::Error::last_os_error());
    }

    Ok(())
}
