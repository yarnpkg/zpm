use rkyv::Archive;
use zpm_macro_enum::zpm_enum;

#[derive(Debug, Clone, thiserror::Error)]
#[error("Unknown ecosystem '{0}'; the supported ones are npm, pypi, and cargo")]
pub struct UnknownEcosystemError(pub String);

/// The name of an ecosystem, as the files write it.
#[zpm_enum(error = UnknownEcosystemError, or_else = |s| Err(UnknownEcosystemError(s.to_string())))]
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord, Archive, rkyv::Serialize, rkyv::Deserialize)]
#[rkyv(derive(PartialEq, Eq, Hash, PartialOrd, Ord))]
pub enum EcosystemName {
    #[literal("npm")]
    Npm,

    #[literal("pypi")]
    Pypi,

    #[literal("cargo")]
    Cargo,
}

impl EcosystemName {
    /// The ecosystem of the workspaces and the dependencies that don't name
    /// theirs.
    pub const DEFAULT: EcosystemName = EcosystemName::Npm;
}
