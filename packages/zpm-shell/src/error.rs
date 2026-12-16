use crate::parser::SyntaxError;

#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum ShellError {
    /// An error that only aborts the current command: its message is printed
    /// on the standard error, and the command fails with exit code 1 (so
    /// `cmd || fallback` still runs the fallback).
    #[error("{0}")]
    Recoverable(String),

    /// An error that aborts the whole execution.
    #[error("{0}")]
    Fatal(String),

    #[error(transparent)]
    Syntax(#[from] SyntaxError),

    /// The execution was interrupted (see `ExecuteOptions::interrupt`); it
    /// stops with the given exit code.
    #[error("Interrupted")]
    Interrupted(i32),
}

impl ShellError {
    pub fn recoverable(message: impl Into<String>) -> Self {
        ShellError::Recoverable(message.into())
    }

    pub fn fatal(message: impl Into<String>) -> Self {
        ShellError::Fatal(message.into())
    }

    pub(crate) fn from_io(error: std::io::Error) -> Self {
        ShellError::Fatal(error.to_string())
    }

    fn severity(&self) -> u8 {
        match self {
            ShellError::Recoverable(_) => 0,
            ShellError::Fatal(_) | ShellError::Syntax(_) => 1,
            ShellError::Interrupted(_) => 2,
        }
    }

    /// Picks the error to report when several commands running at the same
    /// time (in a pipeline) failed.
    pub(crate) fn most_severe(errors: impl IntoIterator<Item = ShellError>) -> Option<ShellError> {
        let mut selected: Option<ShellError> = None;

        for error in errors {
            if selected.as_ref().is_none_or(|current| error.severity() > current.severity()) {
                selected = Some(error);
            }
        }

        selected
    }
}
