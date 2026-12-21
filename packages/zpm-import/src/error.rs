/// Why a lockfile couldn't be read; the install then resolves the
/// dependencies again.
#[derive(thiserror::Error, Clone, Debug, PartialEq, Eq)]
pub enum Error {
    #[error("{0}")]
    SyntaxError(String),

    #[error("the lockfile version is missing")]
    MissingLockfileVersion,

    #[error("lockfile version {0} isn't supported")]
    UnsupportedLockfileVersion(String),
}
