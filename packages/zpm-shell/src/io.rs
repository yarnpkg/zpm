use std::fs::File;
use std::io::{IsTerminal, Read, Write};
use std::process::Stdio;
use std::sync::Arc;

/// A stream used by the shell. Streams are backed by actual OS handles (files
/// or pipes) so that they can be passed as-is to the spawned processes.
#[derive(Debug, Clone)]
pub enum Handle {
    /// Reads nothing, discards everything written to it
    Null,
    File {
        file: Arc<File>,
        is_tty: bool,
    },
}

impl Handle {
    pub fn from_file(file: File) -> Self {
        let is_tty = file.is_terminal();

        Handle::File {file: Arc::new(file), is_tty}
    }

    /// Duplicates the standard input of the current process.
    pub fn inherit_stdin() -> Self {
        Self::from_std(StdStream::Stdin)
    }

    /// Duplicates the standard output of the current process.
    pub fn inherit_stdout() -> Self {
        Self::from_std(StdStream::Stdout)
    }

    /// Duplicates the standard error of the current process.
    pub fn inherit_stderr() -> Self {
        Self::from_std(StdStream::Stderr)
    }

    fn from_std(stream: StdStream) -> Self {
        match stream.duplicate() {
            Some(file) => Handle::from_file(file),
            None => Handle::Null,
        }
    }

    /// Overrides whether the handle should be considered as a terminal, which
    /// affects how the output of background jobs is reported.
    pub fn with_tty(self, value: bool) -> Self {
        match self {
            Handle::Null => Handle::Null,
            Handle::File {file, ..} => Handle::File {file, is_tty: value},
        }
    }

    pub fn is_tty(&self) -> bool {
        matches!(self, Handle::File {is_tty: true, ..})
    }

    /// Whether both handles refer to the same stream.
    pub fn is_same(&self, other: &Handle) -> bool {
        match (self, other) {
            (Handle::Null, Handle::Null) => true,
            (Handle::File {file: a, ..}, Handle::File {file: b, ..}) => Arc::ptr_eq(a, b),
            _ => false,
        }
    }

    pub fn write_all(&self, data: &[u8]) -> std::io::Result<()> {
        match self {
            Handle::Null => Ok(()),
            Handle::File {file, ..} => (&**file).write_all(data),
        }
    }

    pub fn write_str(&self, data: &str) -> std::io::Result<()> {
        self.write_all(data.as_bytes())
    }

    pub fn read(&self, buffer: &mut [u8]) -> std::io::Result<usize> {
        match self {
            Handle::Null => Ok(0),
            Handle::File {file, ..} => (&**file).read(buffer),
        }
    }

    pub fn read_to_end(&self) -> std::io::Result<Vec<u8>> {
        let mut data = vec![];

        if let Handle::File {file, ..} = self {
            (&**file).read_to_end(&mut data)?;
        }

        Ok(data)
    }

    /// Creates a value suitable to be used as stdio for a child process.
    pub fn to_stdio(&self) -> std::io::Result<Stdio> {
        match self {
            Handle::Null => Ok(Stdio::null()),
            Handle::File {file, ..} => Ok(Stdio::from(file.try_clone()?)),
        }
    }

    /// Copies everything from this handle into the other one, until either
    /// the source is exhausted or the destination is closed. Returns false if
    /// the destination got closed.
    pub fn copy_to(&self, target: &Handle) -> std::io::Result<bool> {
        let mut buffer = vec![0u8; 64 * 1024];

        loop {
            let size = match self.read(&mut buffer) {
                Ok(0) => return Ok(true),
                Ok(size) => size,
                Err(error) if error.kind() == std::io::ErrorKind::Interrupted => continue,
                Err(error) => return Err(error),
            };

            match target.write_all(&buffer[..size]) {
                Ok(()) => {},
                Err(error) if is_closed_pipe_error(&error) => return Ok(false),
                Err(error) => return Err(error),
            }
        }
    }
}

pub fn is_closed_pipe_error(error: &std::io::Error) -> bool {
    if error.kind() == std::io::ErrorKind::BrokenPipe {
        return true;
    }

    // ERROR_NO_DATA ("The pipe is being closed")
    #[cfg(windows)]
    if error.raw_os_error() == Some(232) {
        return true;
    }

    false
}

/// Creates an anonymous pipe, returning its read and write ends.
pub fn pipe() -> std::io::Result<(Handle, Handle)> {
    let (reader, writer) = std::io::pipe()?;

    #[cfg(unix)]
    let (reader, writer) = (
        File::from(std::os::fd::OwnedFd::from(reader)),
        File::from(std::os::fd::OwnedFd::from(writer)),
    );

    #[cfg(windows)]
    let (reader, writer) = (
        File::from(std::os::windows::io::OwnedHandle::from(reader)),
        File::from(std::os::windows::io::OwnedHandle::from(writer)),
    );

    Ok((
        Handle::File {file: Arc::new(reader), is_tty: false},
        Handle::File {file: Arc::new(writer), is_tty: false},
    ))
}

enum StdStream {
    Stdin,
    Stdout,
    Stderr,
}

impl StdStream {
    #[cfg(unix)]
    fn duplicate(&self) -> Option<File> {
        use std::os::fd::AsFd;

        let fd = match self {
            StdStream::Stdin => std::io::stdin().as_fd().try_clone_to_owned(),
            StdStream::Stdout => std::io::stdout().as_fd().try_clone_to_owned(),
            StdStream::Stderr => std::io::stderr().as_fd().try_clone_to_owned(),
        };

        fd.ok().map(File::from)
    }

    #[cfg(windows)]
    fn duplicate(&self) -> Option<File> {
        use std::os::windows::io::AsHandle;

        let handle = match self {
            StdStream::Stdin => std::io::stdin().as_handle().try_clone_to_owned(),
            StdStream::Stdout => std::io::stdout().as_handle().try_clone_to_owned(),
            StdStream::Stderr => std::io::stderr().as_handle().try_clone_to_owned(),
        };

        handle.ok().map(File::from)
    }
}
