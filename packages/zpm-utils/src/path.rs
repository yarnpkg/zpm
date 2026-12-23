use std::{collections::BTreeMap, io::{Read, Write}, str::{FromStr, Split}, sync::atomic::{AtomicU64, Ordering}, time::SystemTime};

use rkyv::Archive;

use crate::{diff_data, impl_file_string_from_str, impl_file_string_serialization, path_native::{to_native_path, to_portable_path}, path_resolve::resolve_path, CrossVolumeError, DataType, FromFileString, IoResultExt, PathError, PathIterator, ToFileString, ToHumanString};

static ATOMIC_WRITE_NONCE: AtomicU64 = AtomicU64::new(0);

/// How directory links get created on Windows (cf the `winLinkType`
/// setting); real symlinks are always used on the other platforms.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum LinkType {
    /// Real symlinks, whose relative targets survive the project being
    /// moved around. Creating them requires Developer Mode or elevated
    /// privileges; junctions are used instead when they're unavailable.
    #[default]
    Symlink,

    /// NTFS junctions, which don't require any privilege but always point
    /// to absolute paths.
    Junction,
}

/// Set once we know the current user can't create symlinks, so that we
/// don't keep hitting the same error for every link we create.
#[cfg(windows)]
static WINDOWS_SYMLINKS_UNAVAILABLE: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

/// Tries to create a directory symlink on Windows; returns false when the
/// user isn't allowed to create symlinks.
#[cfg(windows)]
fn windows_symlink_dir(target: &Path, link: &Path) -> Result<bool, PathError> {
    const ERROR_PRIVILEGE_NOT_HELD: i32 = 1314;

    if WINDOWS_SYMLINKS_UNAVAILABLE.load(Ordering::Relaxed) {
        return Ok(false);
    }

    match std::os::windows::fs::symlink_dir(target.to_path_buf(), link.sys_path()) {
        Ok(()) => {
            Ok(true)
        },

        Err(error) if error.raw_os_error() == Some(ERROR_PRIVILEGE_NOT_HELD) => {
            WINDOWS_SYMLINKS_UNAVAILABLE.store(true, Ordering::Relaxed);
            Ok(false)
        },

        Err(error) => {
            Err(error.into())
        },
    }
}

/// Whether the file described by the metadata has any of its executable
/// bits set. Windows doesn't track executability in the file permissions,
/// so files are never reported as executable there.
pub fn metadata_is_executable(metadata: &std::fs::Metadata) -> bool {
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        metadata.permissions().mode() & 0o111 != 0
    }

    #[cfg(not(unix))]
    {
        let _ = metadata;
        false
    }
}

#[derive(Debug)]
pub struct SyncEntry {
    pub rel_path: Path,
    pub kind: SyncEntryKind,
}

#[derive(Debug, PartialEq, Eq)]
pub enum SyncEntryKind {
    Folder,
    Symlink(Path),
    File(String, bool),
}

#[derive(thiserror::Error, Clone, Debug)]
pub enum SyncError {
    #[error("Path error: {0}")]
    PathError(#[from] PathError),

    #[error("Forward path required: {}", .0.to_print_string())]
    ForwardPathRequired(Path),

    #[error("Conflicting path types: {}", .0.to_print_string())]
    ConflictingPathTypes(Path),
}

#[derive(Debug)]
pub struct ExplicitPath {
    pub raw_path: RawPath,
}

impl FromFileString for ExplicitPath {
    type Error = PathError;

    fn from_file_string(s: &str) -> Result<Self, Self::Error> {
        if !s.contains('/') && !(cfg!(windows) && s.contains('\\')) {
            return Err(PathError::InvalidExplicitPathParameter(s.to_string()));
        }

        let raw_path
            = RawPath::try_from(s)?;

        Ok(ExplicitPath { raw_path })
    }
}

impl_file_string_from_str!(ExplicitPath);

#[derive(Clone, Debug, PartialEq, Eq, Hash, PartialOrd, Ord, Archive, rkyv::Serialize, rkyv::Deserialize)]
#[rkyv(derive(PartialEq, Eq, Hash, PartialOrd, Ord))]
pub struct RawPath {
    pub raw: String,
    pub path: Path,
}

impl FromFileString for RawPath {
    type Error = PathError;

    fn from_file_string(s: &str) -> Result<Self, Self::Error> {
        let path = Path::try_from(s)?;
        Ok(RawPath {raw: s.to_string(), path})
    }
}

impl ToFileString for RawPath {
    fn to_file_string(&self) -> String {
        self.raw.clone()
    }
}

impl ToHumanString for RawPath {
    fn to_print_string(&self) -> String {
        self.raw.clone()
    }
}

#[macro_export]
macro_rules! p {
    ($str:expr) => {
        $str.parse::<$crate::Path>().unwrap()
    };
}

impl_file_string_from_str!(RawPath);
impl_file_string_serialization!(RawPath);
#[derive(Clone, Debug, Archive, rkyv::Serialize, rkyv::Deserialize, PartialEq, Eq, Hash, PartialOrd, Ord)]
#[rkyv(compare(PartialEq, PartialOrd), derive(Debug, PartialEq, Eq, Hash, PartialOrd, Ord))]
pub struct Path {
    path: String,
}

impl Path {
    pub fn temp_dir_pattern(str: &str) -> Result<Path, PathError> {
        let name = str.find("<>").map_or_else(|| str.to_string(), |index| {
            let before = &str[..index];
            let after = &str[index + 2..];

            let nonce = std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos();

            format!("{}{:032x}{}", before, nonce, after)
        });

        let mut iteration: usize = 0;

        loop {
            let mut dir
                = Path::try_from(std::env::temp_dir())?;

            dir.join_str(format!("{}-{}", name, iteration));

            match dir.fs_create_dir() {
                Ok(_) => {
                    return Ok(dir);
                },

                Err(e) if e.io_kind() == Some(std::io::ErrorKind::AlreadyExists) => {
                    iteration += 1;
                },

                Err(e) => {
                    return Err(e);
                },
            }
        }
    }

    pub fn temp_root_dir() -> Result<Path, PathError> {
        Path::try_from(std::env::temp_dir())
    }

    pub fn temp_dir() -> Result<Path, PathError> {
        Self::temp_dir_pattern("temp-<>")
    }

    pub fn current_exe() -> Result<Path, PathError> {
        Ok(Path::try_from(std::env::current_exe()?)?)
    }

    pub fn current_dir() -> Result<Path, PathError> {
        Ok(Path::try_from(std::env::current_dir()?)?)
    }

    pub fn home_dir() -> Result<Option<Path>, PathError> {
        // Same lookup order as Node's os.homedir(): Windows shells such as
        // Git Bash set HOME, but native ones only set USERPROFILE. Empty
        // values don't name a folder, so we ignore them.
        Path::home_dir_from(
            std::env::var("HOME").ok(),
            std::env::var("USERPROFILE").ok(),
            cfg!(windows),
        )
    }

    fn home_dir_from(home: Option<String>, user_profile: Option<String>, is_windows: bool) -> Result<Option<Path>, PathError> {
        let home = home
            .filter(|home| !home.is_empty())
            .or_else(|| user_profile.filter(|home| is_windows && !home.is_empty()));

        Ok(home
            .map(|s| Path::try_from(s))
            .transpose()?)
    }

    /** @deprecated Prefer Path::empty() */
    pub fn new() -> Self {
        Path {path: "".to_string()}
    }

    pub fn empty() -> Self {
        Path {path: "".to_string()}
    }

    pub fn root() -> Self {
        Path {path: "/".to_string()}
    }

    pub fn is_empty(&self) -> bool {
        self.path.is_empty()
    }

    pub fn segments(&self) -> Split<'_, char> {
        self.path.split('/')
    }

    /// Iterates over the path and each of its ancestors; see [`PathIterator`]
    /// for the exact contract.
    ///
    /// ```
    /// use zpm_utils::p;
    ///
    /// let path = p!("/a/b/c");
    /// let mut iterator = path.iter_path();
    ///
    /// assert_eq!(iterator.next(), Some(p!("/")));
    /// assert_eq!(iterator.next(), Some(p!("/a")));
    /// assert_eq!(iterator.next(), Some(p!("/a/b")));
    /// assert_eq!(iterator.next(), Some(p!("/a/b/c")));
    /// assert_eq!(iterator.next(), None);
    /// ```
    ///
    /// The iterator can also be used in reverse:
    ///
    /// ```
    /// use zpm_utils::p;
    ///
    /// let path = p!("/a/b/c");
    /// let mut iterator = path.iter_path().rev();
    ///
    /// assert_eq!(iterator.next(), Some(p!("/a/b/c")));
    /// assert_eq!(iterator.next(), Some(p!("/a/b")));
    /// assert_eq!(iterator.next(), Some(p!("/a")));
    /// assert_eq!(iterator.next(), Some(p!("/")));
    /// assert_eq!(iterator.next(), None);
    /// ```
    ///
    /// The iterator will not include the trailing slash:
    ///
    /// ```
    /// use zpm_utils::p;
    ///
    /// let path = p!("/a/b/c/");
    /// let mut iterator = path.iter_path();
    ///
    /// assert_eq!(iterator.next(), Some(p!("/")));
    /// assert_eq!(iterator.next(), Some(p!("/a")));
    /// assert_eq!(iterator.next(), Some(p!("/a/b")));
    /// assert_eq!(iterator.next(), Some(p!("/a/b/c")));
    /// assert_eq!(iterator.next(), None);
    /// ```
    ///
    /// It also works with relative paths:
    ///
    /// ```
    /// use zpm_utils::p;
    ///
    /// let path = p!("a/b/c/");
    /// let mut iterator = path.iter_path();
    ///
    /// assert_eq!(iterator.next(), Some(p!("")));
    /// assert_eq!(iterator.next(), Some(p!("a")));
    /// assert_eq!(iterator.next(), Some(p!("a/b")));
    /// assert_eq!(iterator.next(), Some(p!("a/b/c")));
    /// assert_eq!(iterator.next(), None);
    /// ```
    ///
    /// And in reverse:
    ///
    /// ```
    /// use zpm_utils::p;
    ///
    /// let path = p!("a/b/c");
    /// let mut iterator = path.iter_path().rev();
    ///
    /// assert_eq!(iterator.next(), Some(p!("a/b/c")));
    /// assert_eq!(iterator.next(), Some(p!("a/b")));
    /// assert_eq!(iterator.next(), Some(p!("a")));
    /// assert_eq!(iterator.next(), Some(p!("")));
    /// assert_eq!(iterator.next(), None);
    /// ```
    pub fn iter_path(&self) -> PathIterator<'_> {
        PathIterator::new(self)
    }

    pub fn strip_first_segment(&self) -> Option<Path> {
        if !self.is_relative() {
            return None;
        }

        let Some((_, rest)) = self.path.split_once('/') else {
            return None;
        };

        Some(Path {
            path: rest.to_string(),
        })
    }

    pub fn strip_prefix(&self, prefix: &Path) -> Option<Path> {
        if prefix.is_empty() {
            return Some(self.clone());
        }

        if !self.path.starts_with(prefix.as_str()) {
            return None;
        }

        if self.path.len() == prefix.as_str().len() {
            return Some(Path::new());
        }

        if prefix.path.ends_with('/') {
            return Some(Path {path: self.path[prefix.as_str().len()..].to_string()})
        } else if self.path.chars().nth(prefix.as_str().len()) == Some('/') {
            return Some(Path {path: self.path[prefix.as_str().len() + 1..].to_string()})
        }

        None
    }

    pub fn dirname<'a>(&'a self) -> Option<Path> {
        let mut slice_len
            = self.path.len();

        if self.path.ends_with('/') {
            if self.path.len() > 1 {
                slice_len -= 1;
            } else {
                return None;
            }
        }

        let slice
            = &self.path[..slice_len];

        // Windows drive roots (`/C:` in portable form) have no parent; we
        // don't want to expose `/` as one since it'd resolve to the root
        // of whatever drive the current directory is on.
        if cfg!(windows) && self.is_drive_root() {
            return None;
        }

        if let Some(last_slash) = slice.rfind('/') {
            if last_slash > 0 {
                return Some(Path::from_str(&slice[..last_slash]).unwrap());
            } else {
                return Some(Path::root());
            }
        }

        if slice_len > 0 {
            return Some(Path::new());
        }

        None
    }

    pub fn basename<'a>(&'a self) -> Option<&'a str> {
        let has_trailing_slash = self.path.ends_with('/');

        let initial_slice = if has_trailing_slash {
            &self.path[..self.path.len() - 1]
        } else {
            &self.path
        };

        let first_basename_char = initial_slice
            .rfind('/')
            .map(|i| i + 1)
            .unwrap_or(0);

        if first_basename_char < initial_slice.len() {
            Some(&initial_slice[first_basename_char..])
        } else {
            None
        }
    }

    pub fn without_trailing_separators(&self) -> Path {
        if self.is_root() {
            return self.clone();
        }

        let trimmed = self.path.trim_end_matches('/');

        if trimmed.len() == self.path.len() {
            self.clone()
        } else {
            Path {
                path: trimmed.to_string(),
            }
        }
    }

    pub fn extname<'a>(&'a self) -> Option<&'a str> {
        self.basename().and_then(|basename| {
            if let Some(mut last_dot) = basename.rfind('.') {
                if last_dot > 2 && &basename[last_dot - 2..] == ".d.ts" {
                    last_dot -= 2;
                }

                if last_dot != 0 {
                    Some(&basename[last_dot..])
                } else {
                    None
                }
            } else {
                None
            }
        })
    }

    pub fn components<'a>(&'a self) -> Split<'a, char> {
        self.path.split('/')
    }

    pub fn as_str<'a>(&'a self) -> &'a str {
        self.path.as_str()
    }

    /// The path as native tools expect it; same as `to_file_string` except
    /// on Windows, where backslashes are used as separators. Prefer this
    /// form when exposing paths to other programs through env variables.
    pub fn to_native_string(&self) -> String {
        #[cfg(windows)]
        {
            crate::windows_from_portable(&self.path, '\\').into_owned()
        }

        #[cfg(not(windows))]
        {
            self.path.clone()
        }
    }

    pub fn to_path_buf(&self) -> std::path::PathBuf {
        #[cfg(windows)]
        {
            std::path::PathBuf::from(crate::windows_from_portable(&self.path, '\\').as_ref())
        }

        #[cfg(not(windows))]
        {
            std::path::PathBuf::from(&self.path)
        }
    }

    /// The path in a form accepted by the std APIs, without allocating when
    /// the internal representation already is the native one.
    #[cfg(not(windows))]
    fn sys_path(&self) -> &std::path::Path {
        std::path::Path::new(&self.path)
    }

    #[cfg(windows)]
    fn sys_path(&self) -> std::path::PathBuf {
        self.to_path_buf()
    }

    pub fn is_root(&self) -> bool {
        self.path == "/"
    }

    /// Whether the path is the root of a Windows drive (`/C:` or `/C:/` in
    /// portable form). Always false on other platforms.
    pub fn is_drive_root(&self) -> bool {
        let bytes
            = self.path.as_bytes();

        cfg!(windows)
            && (bytes.len() == 3 || (bytes.len() == 4 && bytes[3] == b'/'))
            && bytes[0] == b'/'
            && bytes[1].is_ascii_alphabetic()
            && bytes[2] == b':'
    }

    /// Whether both paths live on the same volume; always true outside of
    /// Windows, where everything is reachable from the root.
    pub fn is_same_volume(&self, other: &Path) -> bool {
        !cfg!(windows) || crate::path_native::windows_same_volume(&self.path, &other.path)
    }

    pub fn is_absolute(&self) -> bool {
        self.path.starts_with('/')
    }

    pub fn is_relative(&self) -> bool {
        !self.is_absolute()
    }

    pub fn is_forward(&self) -> bool {
        self.is_relative() && !self.is_extern()
    }

    pub fn is_extern(&self) -> bool {
        self.path.starts_with("../") || self.path == ".."
    }

    pub fn to_home_string(&self) -> String {
        let home
            = Path::home_dir()
                .unwrap_or_default();

        if let Some(home) = home {
            if let Some(relative_path) = self.forward_relative_to(&home) {
                let pretty_path
                    = relative_path.to_file_string();

                return format!("~/{}", pretty_path);
            }
        }

        self.to_file_string()
    }

    pub fn sys_set_current_dir(&self) -> Result<(), PathError> {
        std::env::set_current_dir(self.sys_path())?;
        Ok(())
    }

    /// Sets cwd *and* `PWD` to this path's symlinked form. Without
    /// updating `PWD`, child processes (`pwd` etc.) report the
    /// canonical path instead of what the user typed.
    ///
    /// # Safety
    /// Must be called single-threaded during startup; `set_var` is
    /// unsafe in a multi-threaded process.
    pub unsafe fn sys_set_current_dir_with_pwd(&self) -> Result<(), PathError> {
        self.sys_set_current_dir()?;
        // SAFETY: caller contract guarantees single-threaded startup.
        unsafe { std::env::set_var("PWD", self.to_file_string()); }
        Ok(())
    }

    pub fn fs_canonicalize(&self) -> Result<Path, PathError> {
        Ok(Path::try_from(std::fs::canonicalize(self.sys_path())?)?)
    }

    pub fn fs_create_parent(&self) -> Result<&Self, PathError> {
        if let Some(parent) = self.dirname() {
            parent.fs_create_dir_all()?;
        }

        Ok(self)
    }

    pub fn fs_create_dir_all(&self) -> Result<&Self, PathError> {
        std::fs::create_dir_all(self.sys_path())?;
        Ok(self)
    }

    pub fn fs_create_dir(&self) -> Result<&Self, PathError> {
        std::fs::create_dir(self.sys_path())?;
        Ok(self)
    }

    pub fn fs_set_permissions(&self, permissions: std::fs::Permissions) -> Result<&Self, PathError> {
        std::fs::set_permissions(self.sys_path(), permissions)?;
        Ok(self)
    }

    /// Sets the Unix permission bits of the file. Windows has no equivalent
    /// (executability is derived from the file extension), so this is a
    /// no-op there.
    pub fn fs_set_mode(&self, mode: u32) -> Result<&Self, PathError> {
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;

            std::fs::set_permissions(self.sys_path(), std::fs::Permissions::from_mode(mode))?;
        }

        #[cfg(not(unix))]
        let _ = mode;

        Ok(self)
    }

    pub fn fs_symlink_metadata(&self) -> Result<std::fs::Metadata, PathError> {
        Ok(std::fs::symlink_metadata(self.sys_path())?)
    }

    pub fn fs_metadata(&self) -> Result<std::fs::Metadata, PathError> {
        Ok(std::fs::metadata(self.sys_path())?)
    }

    /// Same as `fs_symlink_metadata`, but returns `None` if the path
    /// doesn't exist. Prefer it when probing the filesystem: a missing path
    /// is an expected outcome, so it doesn't go through `PathError` (whose
    /// backtrace is expensive to capture when `RUST_BACKTRACE` is set).
    pub fn fs_symlink_metadata_if_exists(&self) -> Result<Option<std::fs::Metadata>, PathError> {
        Ok(std::fs::symlink_metadata(self.sys_path()).ok_missing()?)
    }

    /// Same as `fs_metadata`, but returns `None` if the path doesn't exist
    /// (see `fs_symlink_metadata_if_exists`).
    pub fn fs_metadata_if_exists(&self) -> Result<Option<std::fs::Metadata>, PathError> {
        Ok(std::fs::metadata(self.sys_path()).ok_missing()?)
    }

    /// Same as `fs_read`, but returns `None` if the path doesn't exist.
    pub fn fs_read_if_exists(&self) -> Result<Option<Vec<u8>>, PathError> {
        Ok(std::fs::read(self.sys_path()).ok_missing()?)
    }

    /// Same as `fs_read_text`, but returns `None` if the path doesn't exist.
    pub fn fs_read_text_if_exists(&self) -> Result<Option<String>, PathError> {
        Ok(std::fs::read_to_string(self.sys_path()).ok_missing()?)
    }

    // The probes below discard the errors, so they query the filesystem
    // directly instead of building a `PathError` (and its backtrace) that
    // would be thrown away.

    pub fn fs_exists(&self) -> bool {
        std::fs::metadata(self.sys_path()).is_ok()
    }

    pub fn fs_is_symlink(&self) -> bool {
        std::fs::symlink_metadata(self.sys_path()).map(|m| m.file_type().is_symlink()).unwrap_or(false)
    }

    pub fn fs_is_file(&self) -> bool {
        std::fs::metadata(self.sys_path()).map(|m| m.is_file()).unwrap_or(false)
    }

    pub fn fs_is_dir(&self) -> bool {
        std::fs::metadata(self.sys_path()).map(|m| m.is_dir()).unwrap_or(false)
    }

    pub fn fs_is_real_dir(&self) -> bool {
        std::fs::symlink_metadata(self.sys_path()).map(|m| m.is_dir()).unwrap_or(false)
    }

    pub fn if_exists(&self) -> Option<Path> {
        if self.fs_exists() {
            Some(self.clone())
        } else {
            None
        }
    }

    pub fn if_file(&self) -> Option<Path> {
        if self.fs_is_file() {
            Some(self.clone())
        } else {
            None
        }
    }

    pub fn if_dir(&self) -> Option<Path> {
        if self.fs_is_dir() {
            Some(self.clone())
        } else {
            None
        }
    }

    pub fn fs_read(&self) -> Result<Vec<u8>, PathError> {
        Ok(std::fs::read(&self.to_path_buf())?)
    }

    pub fn fs_read_prealloc(&self) -> Result<Vec<u8>, PathError> {
        let metadata = self.fs_metadata()?;

        Ok(self.fs_read_with_size(metadata.len())?)
    }

    pub fn fs_read_with_size(&self, size: u64) -> Result<Vec<u8>, PathError> {
        let mut data = Vec::with_capacity(size as usize);

        let mut file = std::fs::File::open(&self.to_path_buf())?;
        file.read_to_end(&mut data)?;

        Ok(data)
    }

    pub fn fs_read_text(&self) -> Result<String, PathError> {
        Ok(std::fs::read_to_string(self.to_path_buf())?)
    }

    pub fn fs_read_text_prealloc(&self) -> Result<String, PathError> {
        let metadata = self.fs_metadata()?;

        Ok(self.fs_read_text_with_size(metadata.len())?)
    }

    pub fn fs_read_text_with_size(&self, size: u64) -> Result<String, PathError> {
        let mut data = String::with_capacity(size as usize);

        let mut file = std::fs::File::open(&self.to_path_buf())?;
        file.read_to_string(&mut data)?;

        Ok(data)
    }

    pub async fn fs_read_text_async(&self) -> Result<String, PathError> {
        Ok(tokio::fs::read_to_string(self.to_path_buf()).await?)
    }

    pub fn fs_read_dir(&self) -> Result<std::fs::ReadDir, PathError> {
        Ok(std::fs::read_dir(&self.to_path_buf())?)
    }

    pub fn fs_write<T: AsRef<[u8]>>(&self, data: T) -> Result<&Self, PathError> {
        std::fs::write(self.to_path_buf(), data)?;
        Ok(self)
    }

    pub fn fs_write_atomic<E, F>(&self, f: F) -> Result<&Self, PathError> where
        E: Into<PathError>,
        F: FnOnce(Path) -> Result<(), E>,
    {
        let parent
            = self.dirname().unwrap_or_default();

        let basename
            = self.basename().unwrap_or("tmp");

        let timestamp
            = SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap_or_default()
                .as_nanos();

        let nonce
            = ATOMIC_WRITE_NONCE.fetch_add(1, Ordering::Relaxed);

        let tmp_name
            = format!(".{}-{}-{}-{}.tmp", basename, std::process::id(), timestamp, nonce);

        let tmp_path
            = parent.with_join_str(tmp_name);

        if let Err(error) = f(tmp_path.clone()).map_err(Into::into) {
            let _ = tmp_path.fs_rm_file().ok_missing();
            return Err(error);
        }

        match tmp_path.fs_rename(self) {
            Ok(_) => {
                Ok(self)
            },

            Err(error) => {
                let _ = tmp_path
                    .fs_rm_file()
                    .ok_missing();

                if error.io_kind() == Some(std::io::ErrorKind::AlreadyExists) {
                    return Err(PathError::AtomicRenameConflict {
                        from: tmp_path,
                        to: self.clone(),
                        inner: std::sync::Arc::new(error),
                    });
                }

                Err(error)
            },
        }
    }

    pub fn fs_write_text<T: AsRef<str>>(&self, text: T) -> Result<&Self, PathError> {
        std::fs::write(self.to_path_buf(), text.as_ref())?;
        Ok(self)
    }

    pub fn fs_set_modified(&self, modified: std::time::SystemTime) -> Result<&Self, PathError> {
        let file
            = std::fs::File::open(self.to_path_buf())?;

        file.set_modified(modified)?;

        Ok(self)
    }

    pub fn fs_append<T: AsRef<[u8]>>(&self, data: T) -> Result<&Self, PathError> {
        let mut file = std::fs::OpenOptions::new()
            .append(true)
            .create(true)
            .open(&self.to_path_buf())?;

        file.write_all(data.as_ref())?;

        Ok(self)
    }

    pub fn fs_append_text<T: AsRef<str>>(&self, text: T) -> Result<&Self, PathError> {
        self.fs_append(text.as_ref())
    }

    pub fn fs_sync_dir(&self, mut entries: BTreeMap<Path, SyncEntryKind>, link_type: LinkType) -> Result<&Self, SyncError> {
        let first_non_forward_path = entries.keys()
            .find(|path| !path.is_forward());

        if let Some(first_non_forward_path) = first_non_forward_path {
            return Err(SyncError::ForwardPathRequired(first_non_forward_path.clone()));
        }

        let entry_keys = entries.keys()
            .cloned()
            .collect::<Vec<_>>();

        for path in entry_keys {
            let dirname = path.dirname()
                .expect("Expected a parent directory for every path");

            for dir in dirname.iter_path() {
                let existing_entry
                    = entries.get(&dir);

                if let Some(existing_entry) = existing_entry {
                    if existing_entry != &SyncEntryKind::Folder {
                        return Err(SyncError::ConflictingPathTypes(dir.clone()));
                    } else {
                        continue;
                    }
                }

                entries.insert(dir, SyncEntryKind::Folder);
            }
        }

        let mut traverse_queue = vec![
            Path::new(),
        ];

        while let Some(path_rel) = traverse_queue.pop() {
            let path_abs
                = self.with_join(&path_rel);

            for entry in path_abs.fs_read_dir()? {
                let entry = entry
                    .map_err(PathError::from)?;

                let file_name = entry
                    .file_name()
                    .into_string()
                    .map_err(|_| PathError::InvalidUtf8Path)?;

                let entry_rel_path = path_rel
                    .with_join_str(&file_name);
                let entry_abs_path = path_abs
                    .with_join_str(&file_name);

                if entries.remove(&entry_rel_path).is_none() {
                    entry_abs_path.fs_rm()?;
                    continue;
                };

                if entry_abs_path.fs_is_real_dir() {
                    traverse_queue.push(entry_rel_path);
                }
            }
        }

        for (path, kind) in entries {
            let path_abs
                = self.with_join(&path);

            path_abs.fs_sync_file(kind, link_type)?;
        }

        Ok(self)
    }

    pub fn fs_sync_file(&self, kind: SyncEntryKind, link_type: LinkType) -> Result<&Self, PathError> {
        match kind {
            SyncEntryKind::Symlink(target)
                => self.fs_symlink_with(&target, link_type),

            SyncEntryKind::File(data, is_exec)
                => self.fs_change(&data, is_exec),

            SyncEntryKind::Folder
                => self.fs_create_dir_all(),
        }
    }

    /// Like `fs_expect` but with a caller-supplied error on
    /// missing/mismatch. Compares content only (no permission bits).
    pub fn fs_expect_with<T, E, F>(&self, expected_data: T, build_err: F) -> Result<&Self, E>
    where
        T: AsRef<[u8]>,
        F: FnOnce() -> E,
        E: From<PathError>,
    {
        let current_content = self.fs_read()
            .ok_missing()?;

        let matches = current_content.as_ref()
            .map(|current| current.as_slice() == expected_data.as_ref())
            .unwrap_or(false);

        if !matches {
            return Err(build_err());
        }

        Ok(self)
    }

    pub fn fs_expect<T: AsRef<[u8]>>(&self, expected_data: T, is_exec: bool) -> Result<&Self, PathError> {
        let current_content
            = self.fs_read()
                .ok_missing()?;

        let update_content = current_content.as_ref()
            .map(|current| current.ne(expected_data.as_ref()))
            .unwrap_or(true);

        if update_content {
            let diff = current_content.as_ref()
                .map(|current| diff_data(current, expected_data.as_ref()));

            return Err(PathError::ImmutableData {
                path: self.clone(),
                diff,
            });
        }

        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;

            let current_mode
                = self.fs_metadata()?
                    .permissions()
                    .mode() & 0o666;

            let expected_mode
                = current_mode | (if is_exec {0o111} else {0});

            if current_mode != expected_mode {
                return Err(PathError::ImmutablePermissions {
                    path: self.clone(),
                    current_mode,
                    expected_mode,
                });
            }
        }

        #[cfg(not(unix))]
        let _ = is_exec;

        Ok(self)
    }

    pub fn fs_change<T: AsRef<[u8]>>(&self, data: T, is_exec: bool) -> Result<&Self, PathError> {
        let path_buf = self.to_path_buf();

        // The file is often missing; work on the io::Result so that this
        // doesn't build a `PathError`
        let update_content = std::fs::read(&path_buf)
            .ok_missing()
            .map(|current| current.map(|current| current.ne(data.as_ref())).unwrap_or(true))?;

        if update_content {
            std::fs::write(&path_buf, data)?;
        }

        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;

            let current_mode
                = self.fs_metadata()?
                    .permissions()
                    .mode() & 0o666;

            let expected_mode
                = current_mode | (if is_exec {0o111} else {0});

            if current_mode != expected_mode {
                let expected_permissions
                    = std::fs::Permissions::from_mode(expected_mode);

                std::fs::set_permissions(&path_buf, expected_permissions)?;
            }
        }

        #[cfg(not(unix))]
        let _ = is_exec;

        Ok(self)
    }

    /**
     * Rename a file or directory to a new location.
     *
     * The source and destination must be on the same device or the function
     * will return an error. Use `fs_move` or `fs_concurrent_move` when this
     * behavior isn't desired.
     */
    pub fn fs_rename(&self, new_path: &Path) -> Result<&Self, PathError> {
        std::fs::rename(self.to_path_buf(), new_path.to_path_buf())?;
        Ok(self)
    }

    pub fn fs_copy_file(&self, new_path: &Path) -> Result<&Self, PathError> {
        std::fs::copy(self.to_path_buf(), new_path.to_path_buf())?;
        Ok(self)
    }

    /**
     * Clone this file or directory tree to `new_path` using the OS
     * copy-on-write primitive (`clonefile` on macOS). The destination
     * must not exist. Fails on platforms or filesystems without
     * support; callers are expected to fall back to a regular copy.
     */
    pub fn fs_clonefile(&self, new_path: &Path) -> Result<&Self, PathError> {
        #[cfg(target_os = "macos")]
        {
            use std::os::unix::ffi::OsStrExt;

            let source = std::ffi::CString::new(self.to_path_buf().as_os_str().as_bytes())
                .map_err(|_| std::io::Error::from(std::io::ErrorKind::InvalidInput))?;
            let target = std::ffi::CString::new(new_path.to_path_buf().as_os_str().as_bytes())
                .map_err(|_| std::io::Error::from(std::io::ErrorKind::InvalidInput))?;

            if unsafe {libc::clonefile(source.as_ptr(), target.as_ptr(), 0)} != 0 {
                return Err(std::io::Error::last_os_error().into());
            }

            Ok(self)
        }

        #[cfg(not(target_os = "macos"))]
        {
            let _ = new_path;

            Err(std::io::Error::new(std::io::ErrorKind::Unsupported, "clonefile is not supported on this platform").into())
        }
    }

    pub fn fs_copy(&self, new_path: &Path) -> Result<&Self, PathError> {
        match self.fs_is_dir() {
            true => {
                new_path.fs_create_dir_all()?;
                for entry in self.fs_read_dir()? {
                    let entry = entry?;
                    let entry_path = Path::try_from(entry.path())?;

                    let destination_path = new_path.with_join(&Path::try_from(entry.file_name())?);

                    entry_path.fs_copy(&destination_path)?;
                }
            },
            false => {
                std::fs::copy(self.to_path_buf(), new_path.to_path_buf())?;
            },
        };

        Ok(self)
    }

    /**
     * Move a file or directory to a new location, copying it if the source and
     * destination are on different devices.
     *
     * The function will return an error if the destination already exists; prefer
     * using `fs_concurrent_move` when multiple processes may try to write into
     * the same location and you don't care which one succeeds first.
     */
    pub fn fs_move(&self, new_path: &Path) -> Result<&Self, PathError> {
        match std::fs::rename(self.to_path_buf(), new_path.to_path_buf()) {
            Ok(_) => Ok(self),
            Err(err) if err.kind() == std::io::ErrorKind::CrossesDevices => {
                self.fs_copy(new_path)?;
                self.fs_rm()
            },
            Err(err) => Err(err.into()),
        }
    }

    /**
     * Move a file or directory to a new location, copying it if the source and
     * destination are on different devices.
     *
     * This function will discard errors about the destination already existing,
     * making it safe to use when multiple processes could write into the same
     * location but you don't care which one succeeds first.
     */
    pub fn fs_concurrent_move(&self, new_path: &Path) -> Result<&Self, PathError> {
        self.fs_move(new_path)
            .discard_io_error(|kind| {
                kind == std::io::ErrorKind::DirectoryNotEmpty
                    || kind == std::io::ErrorKind::AlreadyExists
                    // Windows reports an access error when renaming a folder
                    // onto one that already exists
                    || (cfg!(windows) && kind == std::io::ErrorKind::PermissionDenied && new_path.fs_is_dir())
            })
            .map(|_| self)
    }

    pub fn fs_rm_file(&self) -> Result<&Self, PathError> {
        // Directory links (symlinks and junctions) can only be removed
        // through the directory APIs on Windows.
        #[cfg(windows)]
        if self.fs_is_dir_link() {
            std::fs::remove_dir(self.sys_path())?;
            return Ok(self);
        }

        std::fs::remove_file(self.sys_path())?;
        Ok(self)
    }

    pub fn fs_rm(&self) -> Result<&Self, PathError> {
        match self.fs_is_real_dir() {
            true => {
                std::fs::remove_dir_all(self.sys_path())?;
            },

            false => {
                self.fs_rm_file()?;
            },
        }

        Ok(self)
    }

    #[cfg(windows)]
    fn fs_is_dir_link(&self) -> bool {
        use std::os::windows::fs::FileTypeExt;

        std::fs::symlink_metadata(self.sys_path())
            .map(|metadata| metadata.file_type().is_symlink_dir())
            .unwrap_or(false)
    }

    /// Creates a symlink at this path pointing to `target`, which is
    /// resolved relative to the symlink's parent directory when relative.
    pub fn fs_symlink(&self, target: &Path) -> Result<&Self, PathError> {
        self.fs_symlink_with(target, LinkType::default())
    }

    /// Same as `fs_symlink`, but lets the caller pick how directory links
    /// are created on Windows (see `LinkType`). Since creating symlinks
    /// requires either Developer Mode or elevated privileges there, we fall
    /// back to junctions for directories, and to hardlinks (or copies) for
    /// files, when the system refuses to create them.
    pub fn fs_symlink_with(&self, target: &Path, link_type: LinkType) -> Result<&Self, PathError> {
        #[cfg(unix)]
        {
            let _ = link_type;
            std::os::unix::fs::symlink(&target.path, &self.path)?;
        }

        #[cfg(windows)]
        {
            let mut link_dir
                = self.dirname().unwrap_or_default();

            if !link_dir.is_absolute() {
                link_dir = Path::current_dir()?.with_join(&link_dir);
            }

            let target_abs
                = link_dir.with_join(target);

            if target_abs.fs_is_file() {
                let link_result
                    = std::os::windows::fs::symlink_file(target.to_path_buf(), self.sys_path())
                        .or_else(|_| std::fs::hard_link(target_abs.sys_path(), self.sys_path()))
                        .or_else(|_| std::fs::copy(target_abs.sys_path(), self.sys_path()).map(|_| ()));

                link_result?;
            } else if link_type == LinkType::Junction || !windows_symlink_dir(target, self)? {
                junction::create(target_abs.sys_path(), self.sys_path())?;
            }
        }

        Ok(self)
    }

    /// Whether this path is a symlink resolving to `target` (which is
    /// interpreted relative to the symlink's parent directory). On Windows,
    /// directory links may be junctions whose targets are always absolute,
    /// so we compare the resolved locations rather than the raw content.
    pub fn fs_is_symlink_to(&self, target: &Path) -> Result<bool, PathError> {
        let current_target
            = self.fs_read_link()?;

        if cfg!(windows) {
            let parent
                = self.dirname().unwrap_or_default();

            Ok(parent.with_join(&current_target) == parent.with_join(target))
        } else {
            Ok(&current_target == target)
        }
    }

    pub fn fs_read_link(&self) -> Result<Path, PathError> {
        Ok(Path::try_from(std::fs::read_link(&self.to_path_buf())?)?)
    }

    pub fn without_ext(&self) -> Path {
        self.with_ext("")
    }

    pub fn with_ext(&self, ext: &str) -> Path {
        let mut copy = self.clone();
        copy.set_ext(ext);
        copy
    }

    pub fn set_ext(&mut self, ext: &str) -> &mut Self {
        let has_trailing_slash = self.path.ends_with('/');

        let initial_slice = if has_trailing_slash {
            &self.path[..self.path.len() - 1]
        } else {
            &self.path
        };

        let first_basename_char = initial_slice
            .rfind('/')
            .map(|i| i + 1)
            .unwrap_or(0);

        let mut ext_char = self.path[first_basename_char..]
            .rfind('.')
            .map(|i| i + first_basename_char)
            .unwrap_or(initial_slice.len());

        if ext_char == first_basename_char {
            ext_char = self.path.len();
        }

        if ext_char > 2 && &self.path[ext_char - 2..] == ".d.ts" {
            ext_char -= 2;
        }

        let mut copy = self.path[..ext_char].to_string();
        copy.push_str(ext);

        if has_trailing_slash {
            copy.push('/');
        }

        self.path = copy;
        self
    }

    pub fn with_join(&self, other: &Path) -> Path {
        let mut copy = self.clone();
        copy.join(other);
        copy
    }

    pub fn with_join_str<T>(&self, other: T) -> Path
    where
        T: AsRef<str>,
    {
        let mut copy = self.clone();
        copy.join_str(other);
        copy
    }

    pub fn join(&mut self, other: &Path) -> &mut Self {
        if !other.path.is_empty() {
            if self.path.is_empty() || other.is_absolute() {
                self.path = other.path.clone();
            } else {
                if !self.path.ends_with('/') {
                    self.path.push('/');
                }
                self.path.push_str(&other.path);
                self.normalize();
            }
        }

        self
    }

    pub fn join_str<T>(&mut self, other: T) -> &mut Self where T: AsRef<str> {
        self.join(&Path::from_str(other.as_ref()).unwrap())
    }

    /// Appends the segments to the path without interpreting them as a
    /// native path first. Unlike `with_join_str`, segments starting with a
    /// Windows drive (`C:/foo`) are appended like any other rather than
    /// replacing the path, which matters for paths embedding the location of
    /// a folder that lives on another drive (see the virtual paths).
    pub fn with_join_segments<'a>(&self, segments: impl IntoIterator<Item = &'a str>) -> Path {
        let mut copy
            = self.clone();

        for segment in segments {
            if !copy.path.is_empty() && !copy.path.ends_with('/') {
                copy.path.push('/');
            }

            copy.path.push_str(segment);
        }

        copy.normalize();
        copy
    }

    /// ```
    /// use zpm_utils::p;

    /// assert_eq!(p!("/a/b").contains(&p!("/a/b")), true);
    /// assert_eq!(p!("/a/b").contains(&p!("/a/b/")), true);
    /// assert_eq!(p!("/a/b").contains(&p!("/a/b/c")), true);

    /// assert_eq!(p!("a/b").contains(&p!("a/b")), true);
    /// assert_eq!(p!("a/b").contains(&p!("a/b/")), true);
    /// assert_eq!(p!("a/b").contains(&p!("a/b/c")), true);

    /// assert_eq!(p!("/a/b/").contains(&p!("a/b")), false);
    /// assert_eq!(p!("/a/b").contains(&p!("a/bc")), false);

    /// assert_eq!(p!("a/b/").contains(&p!("a/b")), false);
    /// assert_eq!(p!("a/b").contains(&p!("a/bc")), false);
    /// ```
    pub fn contains(&self, other: &Path) -> bool {
        let self_as_str
            = self.as_str();
        let other_as_str
            = other.as_str();

        if !other_as_str.starts_with(self_as_str) {
            return false;
        }

        if other_as_str.len() == self_as_str.len() {
            return true;
        }

        let self_as_bytes
            = self_as_str.as_bytes();
        let other_as_bytes
            = other_as_str.as_bytes();

        if other_as_bytes[self_as_bytes.len()] != b'/' {
            return false;
        }

        true
    }

    pub fn forward_relative_to(&self, other: &Path) -> Option<Path> {
        if other.contains(self) {
            Some(self.portable_relative_to(other))
        } else {
            None
        }
    }

    /// The relative path leading from `other` to this path. Both must be
    /// absolute.
    ///
    /// Fails when the paths live on different Windows volumes, since `..`
    /// can't climb out of a drive or a share. The error carries the absolute
    /// path, for the callers able to use one instead:
    ///
    /// ```ignore
    /// let target = path.relative_to(&base).unwrap_or_else(CrossVolumeError::into_absolute);
    /// ```
    pub fn relative_to(&self, other: &Path) -> Result<Path, CrossVolumeError> {
        if !self.is_same_volume(other) {
            return Err(CrossVolumeError::new(self.clone(), other.clone()));
        }

        // Shares may be spelled with different cases, which mustn't be
        // mistaken for different folders (`../../../SERVER/share/foo`)
        let volume_len = match cfg!(windows) {
            true => crate::path_native::windows_volume(&other.path).len(),
            false => 0,
        };

        if self.path[..volume_len] == other.path[..volume_len] {
            return Ok(self.portable_relative_to(other));
        }

        let aligned_path = Path {
            path: format!("{}{}", &other.path[..volume_len], &self.path[volume_len..]),
        };

        Ok(aligned_path.portable_relative_to(other))
    }

    /// Same as `relative_to`, but treats the volumes as folders of a
    /// common root (which is how portable paths represent them), so that
    /// `/D:/foo` relative to `/C:/bar` is `../../D:/foo`. Don't use it
    /// directly: go through `relative_to`, and decide what crossing volumes
    /// means for the caller.
    pub(crate) fn portable_relative_to(&self, other: &Path) -> Path {
        assert!(self.is_absolute());
        assert!(other.is_absolute());

        let ends_with_slash = self.path.ends_with('/');

        let self_components: Vec<&str> = self.path.trim_end_matches('/').split('/').collect();
        let other_components: Vec<&str> = other.path.trim_end_matches('/').split('/').collect();

        let common_prefix_length = self_components.iter()
            .zip(other_components.iter())
            .take_while(|(a, b)| a == b)
            .count();

        let mut relative_path = vec![];

        for _ in common_prefix_length..other_components.len() {
            if other_components[common_prefix_length..].len() > 0 {
                relative_path.push("..");
            }
        }

        for component in self_components[common_prefix_length..].iter() {
            relative_path.push(*component);
        }

        if ends_with_slash {
            relative_path.push("");
        }

        if relative_path.is_empty() {
            Path::new()
        } else {
            Path::from_str(&relative_path.join("/")).unwrap()
        }
    }

    fn normalize(&mut self) {
        self.path = resolve_path(&self.path);
    }
}

impl Default for Path {
    fn default() -> Self {
        Path::new()
    }
}

impl TryFrom<std::ffi::OsString> for Path {
    type Error = PathError;

    fn try_from(value: std::ffi::OsString) -> Result<Self, Self::Error> {
        Path::try_from(value.as_os_str())
    }
}

impl TryFrom<&std::ffi::OsStr> for Path {
    type Error = PathError;

    fn try_from(value: &std::ffi::OsStr) -> Result<Self, Self::Error> {
        Ok(Path::from_str(value.to_str().ok_or(PathError::InvalidUtf8Path)?)?)
    }
}

impl TryFrom<std::path::PathBuf> for Path {
    type Error = PathError;

    fn try_from(value: std::path::PathBuf) -> Result<Self, Self::Error> {
        Path::try_from(value.as_os_str())
    }
}

impl TryFrom<&std::path::Path> for Path {
    type Error = PathError;

    fn try_from(value: &std::path::Path) -> Result<Self, Self::Error> {
        Path::try_from(value.as_os_str())
    }
}

impl FromFileString for Path {
    type Error = PathError;

    fn from_file_string(s: &str) -> Result<Self, Self::Error> {
        Ok(Path {path: resolve_path(&to_portable_path(s))})
    }
}

impl ToFileString for Path {
    fn to_file_string(&self) -> String {
        to_native_path(&self.path).into_owned()
    }
}

impl ToHumanString for Path {
    fn to_print_string(&self) -> String {
        DataType::Path.colorize(&self.to_home_string())
    }
}

#[cfg(test)]
mod tests {
    use std::str::FromStr;

    use super::Path;

    #[test]
    fn normalizes_repeated_trailing_separators() {
        assert_eq!(Path::from_str("foo//").unwrap().as_str(), "foo/");
        assert_eq!(Path::from_str("/foo///").unwrap().as_str(), "/foo/");
        assert_eq!(Path::from_str("///").unwrap().as_str(), "/");
    }

    #[test]
    fn computes_relative_paths() {
        let relative = |path: &str, base: &str| {
            Path { path: path.to_string() }
                .relative_to(&Path { path: base.to_string() })
                .map(|path| path.as_str().to_string())
        };

        assert_eq!(relative("/a/b/c", "/a").as_deref(), Ok("b/c"));
        assert_eq!(relative("/a/b", "/a/c/d").as_deref(), Ok("../../b"));
        assert_eq!(relative("/a/b/", "/a").as_deref(), Ok("b/"));
        assert_eq!(relative("/a", "/a").as_deref(), Ok(""));

        assert_eq!(relative("/C:/a/b", "/C:/a").as_deref(), Ok("b"));
        assert_eq!(relative("/C:/a", "/C:/b/c").as_deref(), Ok("../../a"));
        assert_eq!(relative("/unc/server/share/a", "/unc/server/share/b").as_deref(), Ok("../a"));
    }

    #[cfg(windows)]
    #[test]
    fn refuses_relative_paths_across_volumes() {
        let path = |path: &str| Path { path: path.to_string() };

        for (target, base) in [
            ("/D:/a/b", "/C:/a"),
            ("/D:/", "/C:/"),
            ("/unc/server/share/a", "/C:/a"),
            ("/C:/a", "/unc/server/share/a"),
            ("/unc/server/share/a", "/unc/server/other/a"),
            ("/unc/server/share/a", "/unc/other/share/a"),
        ] {
            let error = path(target).relative_to(&path(base)).unwrap_err();
            assert_eq!(error.into_absolute().as_str(), target, "{} from {}", target, base);
        }

        let error = path("/D:/a/b").relative_to(&path("/C:/c/d")).unwrap_err();
        assert_eq!(error.into_portable_relative().as_str(), "../../../D:/a/b");

        // Windows doesn't care about the case of server and share names
        assert_eq!(path("/unc/SERVER/Share/a").relative_to(&path("/unc/server/share/b")).unwrap().as_str(), "../a");
    }

    #[cfg(not(windows))]
    #[test]
    fn has_no_volumes_outside_of_windows() {
        let path = |path: &str| Path { path: path.to_string() };

        assert_eq!(path("/D:/a").relative_to(&path("/C:/b")).unwrap().as_str(), "../../D:/a");
    }

    #[test]
    fn joins_segments_without_interpreting_them() {
        let base = Path { path: "/C:/project/__virtual__/hash/3".to_string() };

        assert_eq!(base.with_join_segments(["D:", "packages", "foo"]).as_str(), "/C:/project/__virtual__/hash/3/D:/packages/foo");
        assert_eq!(base.with_join_segments(["packages", "..", "foo"]).as_str(), "/C:/project/__virtual__/hash/3/foo");
        assert_eq!(Path::new().with_join_segments(["foo", "bar"]).as_str(), "foo/bar");
    }

    #[test]
    fn removes_trailing_separators() {
        assert_eq!(Path::from_str("foo/").unwrap().without_trailing_separators().as_str(), "foo");
        assert_eq!(Path::from_str("/foo/").unwrap().without_trailing_separators().as_str(), "/foo");
        assert_eq!(Path::from_str("/").unwrap().without_trailing_separators().as_str(), "/");
        assert_eq!(Path::new().without_trailing_separators().as_str(), "");
    }

    #[test]
    fn home_dir_ignores_empty_values() {
        let home_dir = |home: Option<&str>, user_profile: Option<&str>, is_windows: bool| {
            Path::home_dir_from(home.map(str::to_string), user_profile.map(str::to_string), is_windows)
                .unwrap()
                .map(|path| path.as_str().to_string())
        };

        assert_eq!(home_dir(Some("/home/user"), Some("/profile"), true), Some("/home/user".to_string()));
        assert_eq!(home_dir(None, Some("/profile"), true), Some("/profile".to_string()));
        assert_eq!(home_dir(Some(""), Some("/profile"), true), Some("/profile".to_string()));
        assert_eq!(home_dir(Some(""), Some(""), true), None);
        assert_eq!(home_dir(None, None, true), None);

        assert_eq!(home_dir(Some("/home/user"), None, false), Some("/home/user".to_string()));
        assert_eq!(home_dir(Some(""), Some("/profile"), false), None);
        assert_eq!(home_dir(None, Some("/profile"), false), None);
    }
}

impl_file_string_from_str!(Path);
impl_file_string_serialization!(Path);
