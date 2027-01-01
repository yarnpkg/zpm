use std::{hash::Hash, str::FromStr, sync::LazyLock};

use zpm_utils::EcoString;
use regex::Regex;
use rkyv::Archive;
use zpm_macro_enum::zpm_enum;
use zpm_utils::{DataType, Hash64, Path, ToFileString, UrlEncoded};

use crate::{CargoGitSource, CargoRangeParameters, CargoRequirement, PeerRange, PypiRangeParameters, PypiSpecifierSet, SemverPeerRange};

use super::{Descriptor, EcosystemName, Ident, Registry};

pub static EXPLICIT_PATH_REGEX: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"^\.{0,2}/").unwrap()
});

fn format_registry_semver(ident: &Option<Ident>, range: &zpm_semver::Range) -> String {
    match ident {
        Some(ident) => format!("npm:{}@{}", ident.to_file_string(), range.to_file_string()),
        None => format!("npm:{}", range.to_file_string()),
    }
}

fn format_registry_tag(ident: &Option<Ident>, tag: &str) -> String {
    match ident {
        Some(ident) => format!("npm:{}@{}", ident.to_file_string(), tag),
        None => format!("npm:{}", tag),
    }
}

fn format_pypi_parameters(parameters: &Option<PypiRangeParameters>) -> String {
    match parameters {
        Some(parameters) if !parameters.is_empty() => format!("#{}", parameters.to_file_string()),
        _ => String::new(),
    }
}

fn format_pypi_specifier(ident: &Option<Ident>, specifier: &PypiSpecifierSet, parameters: &Option<PypiRangeParameters>) -> String {
    let base = match ident {
        Some(ident) => format!("pypi:{}@{}", ident.to_file_string(), specifier.to_file_string()),
        None => format!("pypi:{}", specifier.to_file_string()),
    };

    format!("{}{}", base, format_pypi_parameters(parameters))
}

fn format_pypi_tag(ident: &Option<Ident>, tag: &str, parameters: &Option<PypiRangeParameters>) -> String {
    let base = match ident {
        Some(ident) => format!("pypi:{}@{}", ident.to_file_string(), tag),
        None => format!("pypi:{}", tag),
    };

    format!("{}{}", base, format_pypi_parameters(parameters))
}

fn format_cargo(ident: &Option<Ident>, requirement: &CargoRequirement, parameters: &Option<CargoRangeParameters>) -> String {
    let base = match ident {
        Some(ident) => format!("cargo:{}@{}", ident.to_file_string(), requirement.to_file_string()),
        None => format!("cargo:{}", requirement.to_file_string()),
    };

    match parameters {
        Some(parameters) => format!("{}#{}", base, parameters.to_file_string()),
        None => base,
    }
}

fn format_cargo_git(ident: &Option<Ident>, source: &CargoGitSource, requirement: &Option<CargoRequirement>, parameters: &Option<CargoRangeParameters>) -> String {
    let base = match ident {
        Some(ident) => format!("cargo:{}@{}", ident.to_file_string(), source.to_file_string()),
        None => format!("cargo:{}", source.to_file_string()),
    };

    let requirement = requirement.as_ref()
        .map(|requirement| format!("version={}", requirement.to_file_string()));
    let parameters = parameters.as_ref()
        .map(|parameters| parameters.to_file_string());

    match requirement.into_iter().chain(parameters).collect::<Vec<_>>() {
        parameters if parameters.is_empty() => base,
        parameters => format!("{}#{}", base, parameters.join("&")),
    }
}

fn format_jsr_semver(ident: &Option<Ident>, range: &zpm_semver::Range) -> String {
    match ident {
        Some(ident) => format!("jsr:{}@{}", ident.to_file_string(), range.to_file_string()),
        None => format!("jsr:{}", range.to_file_string()),
    }
}

fn format_jsr_tag(ident: &Option<Ident>, tag: &str) -> String {
    match ident {
        Some(ident) => format!("jsr:{}@{}", ident.to_file_string(), tag),
        None => format!("jsr:{}", tag),
    }
}

fn format_path_range(path: &str) -> String {
    if EXPLICIT_PATH_REGEX.is_match(path) {
        path.to_string()
    } else {
        format!("file:{}", path)
    }
}


#[derive(thiserror::Error, Clone, Debug)]
pub enum RangeError {
    #[error("Invalid range: {0}")]
    SyntaxError(String),

    #[error("Parsing error: {0}")]
    SemverError(#[from] zpm_semver::Error),

    #[error("Cannot convert range to peer range: {0}")]
    PeerRangeError(String),

    #[error(transparent)]
    FromUtf8Error(#[from] std::string::FromUtf8Error),
}

#[zpm_enum(error = RangeError, or_else = |s| Err(RangeError::SyntaxError(s.to_string())))]
#[derive(Clone, Debug, PartialEq, Eq, Hash, PartialOrd, Ord, Archive, rkyv::Serialize, rkyv::Deserialize)]
#[rkyv(derive(PartialEq, Eq, PartialOrd, Ord, Hash))]
#[derive_variants(Clone, Debug, PartialEq, Eq, Hash, PartialOrd, Ord, Archive, rkyv::Serialize, rkyv::Deserialize)]
#[variant_struct_attr(rkyv(derive(PartialEq, Eq, PartialOrd, Ord, Hash)))]
pub enum Range {
    #[no_pattern]
    #[to_file_string(|| "missing!".to_string())]
    #[to_print_string(|| DataType::Range.colorize("missing!"))]
    MissingPeerDependency,

    #[pattern(r"builtin:(?<range>.*)")]
    #[to_file_string(|params| format!("builtin:{}", params.range.to_file_string()))]
    #[to_print_string(|params| DataType::Range.colorize(&format!("builtin:{}", params.range.to_file_string())))]
    Builtin {
        range: zpm_semver::Range,
    },

    #[pattern(r"(?<range>.*)")]
    #[to_file_string(|params| params.range.to_file_string())]
    #[to_print_string(|params| DataType::Range.colorize(&params.range.to_file_string()))]
    AnonymousSemver {
        range: zpm_semver::Range,
    },

    #[pattern(r"npm:(?:(?<ident>.*)@)?(?<range>.*)")]
    #[to_file_string(|params| format_registry_semver(&params.ident, &params.range))]
    #[to_print_string(|params| DataType::Range.colorize(&format_registry_semver(&params.ident, &params.range)))]
    RegistrySemver {
        ident: Option<Ident>,
        range: zpm_semver::Range,
    },

    #[pattern(r"npm:(?:(?<ident>.*)@)?(?<tag>[-a-z0-9._^v][-a-z0-9._]*)")]
    #[to_file_string(|params| format_registry_tag(&params.ident, params.tag.as_str()))]
    #[to_print_string(|params| DataType::Range.colorize(&format_registry_tag(&params.ident, params.tag.as_str())))]
    RegistryTag {
        ident: Option<Ident>,
        tag: EcoString,
    },

    #[pattern(r"pypi:(?:(?<ident>(?:@[^#@]+/)?[^#@]+)@)?(?<specifier>[^#]*)(?:#(?<parameters>[^#]+))?")]
    #[to_file_string(|params| format_pypi_specifier(&params.ident, &params.specifier, &params.parameters))]
    #[to_print_string(|params| DataType::Range.colorize(&format_pypi_specifier(&params.ident, &params.specifier, &params.parameters)))]
    PypiSpecifier {
        ident: Option<Ident>,
        specifier: PypiSpecifierSet,
        parameters: Option<PypiRangeParameters>,
    },

    #[pattern(r"pypi:(?:(?<ident>(?:@[^#@]+/)?[^#@]+)@)?(?<tag>[-a-z0-9._^v][-a-z0-9._]*)(?:#(?<parameters>[^#]+))?")]
    #[to_file_string(|params| format_pypi_tag(&params.ident, params.tag.as_str(), &params.parameters))]
    #[to_print_string(|params| DataType::Range.colorize(&format_pypi_tag(&params.ident, params.tag.as_str(), &params.parameters)))]
    PypiTag {
        ident: Option<Ident>,
        tag: EcoString,
        parameters: Option<PypiRangeParameters>,
    },

    /// A crate. The parameters are absent when the dependency asks for
    /// the default features of the crate, and nothing else.
    #[pattern(r"cargo:(?:(?<ident>[^#@]+)@)?(?<requirement>[^#@]*)(?:#(?<parameters>[^#]+))?")]
    #[to_file_string(|params| format_cargo(&params.ident, &params.requirement, &params.parameters))]
    #[to_print_string(|params| DataType::Range.colorize(&format_cargo(&params.ident, &params.requirement, &params.parameters)))]
    Cargo {
        ident: Option<Ident>,
        requirement: CargoRequirement,
        parameters: Option<CargoRangeParameters>,
    },

    /// A crate from a git repository, which may have several: it's the one
    /// of the given name, or else of the name of the dependency. What it
    /// requires of its version, if anything, is only checked; there's nothing
    /// to choose from.
    #[pattern(r"cargo:(?:(?<ident>[^#@]+)@)?(?<source>git\+[^#]+)(?:#(?:version=(?<requirement>[^#&]+)(?:&|$))?(?<parameters>[^#]+)?)?")]
    #[to_file_string(|params| format_cargo_git(&params.ident, &params.source, &params.requirement, &params.parameters))]
    #[to_print_string(|params| DataType::Range.colorize(&format_cargo_git(&params.ident, &params.source, &params.requirement, &params.parameters)))]
    CargoGit {
        ident: Option<Ident>,
        source: CargoGitSource,
        requirement: Option<CargoRequirement>,
        parameters: Option<CargoRangeParameters>,
    },

    #[pattern(r"jsr:(?:(?<ident>.*)@)?(?<range>.*)")]
    #[to_file_string(|params| format_jsr_semver(&params.ident, &params.range))]
    #[to_print_string(|params| DataType::Range.colorize(&format_jsr_semver(&params.ident, &params.range)))]
    JsrSemver {
        ident: Option<Ident>,
        range: zpm_semver::Range,
    },

    #[pattern(r"jsr:(?:(?<ident>.*)@)?(?<tag>[-a-z0-9._^v][-a-z0-9._]*)")]
    #[to_file_string(|params| format_jsr_tag(&params.ident, params.tag.as_str()))]
    #[to_print_string(|params| DataType::Range.colorize(&format_jsr_tag(&params.ident, params.tag.as_str())))]
    JsrTag {
        ident: Option<Ident>,
        tag: EcoString,
    },

    #[pattern(r"link:(?<path>.*)")]
    #[to_file_string(|params| format!("link:{}", params.path))]
    #[to_print_string(|params| DataType::Range.colorize(&format!("link:{}", params.path)))]
    Link {
        path: String,
    },

    #[pattern(r"portal:(?<path>.*)")]
    #[to_file_string(|params| format!("portal:{}", params.path))]
    #[to_print_string(|params| DataType::Range.colorize(&format!("portal:{}", params.path)))]
    Portal {
        path: String,
    },

    #[pattern(r"exec:(?<path>.*)")]
    #[to_file_string(|params| format!("exec:{}", params.path))]
    #[to_print_string(|params| DataType::Range.colorize(&format!("exec:{}", params.path)))]
    Exec {
        path: String,
    },

    #[pattern(r"file:(?<path>.*\.(?:tgz|tar\.gz))")]
    #[pattern(r"(?<path>\.{0,2}/.*\.(?:tgz|tar\.gz))")]
    #[to_file_string(|params| format_path_range(&params.path))]
    #[to_print_string(|params| DataType::Range.colorize(&format_path_range(&params.path)))]
    Tarball {
        path: String,
    },

    #[pattern(r"file:(?<path>.*)")]
    #[pattern(r"(?<path>\.{0,2}/.*)")]
    #[to_file_string(|params| format_path_range(&params.path))]
    #[to_print_string(|params| DataType::Range.colorize(&format_path_range(&params.path)))]
    Folder {
        path: String,
    },

    /// A range of a package of an ecosystem, which it doesn't tell by itself
    /// (cf `Range::is_location`): `ecosystem:pypi/git+https://...` is a
    /// Python package, the same range without the prefix a package of npm.
    /// The packages forward their ecosystem to these dependencies.
    #[pattern(r"ecosystem:(?<ecosystem>[a-z]+)/(?<inner>.*)$")]
    #[to_file_string(|params| format!("ecosystem:{}/{}", params.ecosystem.to_file_string(), params.inner.to_file_string()))]
    #[to_print_string(|params| DataType::Range.colorize(&format!("ecosystem:{}/{}", params.ecosystem.to_file_string(), params.inner.to_file_string())))]
    #[struct_attr(rkyv(serialize_bounds(__S: rkyv::ser::Writer + rkyv::ser::Allocator + rkyv::ser::Sharing, <__S as rkyv::rancor::Fallible>::Error: rkyv::rancor::Source)))]
    #[struct_attr(rkyv(deserialize_bounds(__D: rkyv::de::Pooling, <__D as rkyv::rancor::Fallible>::Error: rkyv::rancor::Source)))]
    #[struct_attr(rkyv(bytecheck(bounds(__C: rkyv::validation::ArchiveContext + rkyv::validation::SharedContext, <__C as rkyv::rancor::Fallible>::Error: rkyv::rancor::Source))))]
    Qualified {
        ecosystem: EcosystemName,
        #[rkyv(omit_bounds)]
        inner: Box<Range>,
    },

    #[pattern(r"patch:(?<inner>.*)#(?<path>.*)$")]
    #[to_file_string(|params| format!("patch:{}#{}", params.inner.to_file_string(), params.path))]
    #[to_print_string(|params| DataType::Range.colorize(&format!("patch:{}#{}", params.inner.to_file_string(), params.path)))]
    #[struct_attr(rkyv(serialize_bounds(__S: rkyv::ser::Writer + rkyv::ser::Allocator + rkyv::ser::Sharing, <__S as rkyv::rancor::Fallible>::Error: rkyv::rancor::Source)))]
    #[struct_attr(rkyv(deserialize_bounds(__D: rkyv::de::Pooling, <__D as rkyv::rancor::Fallible>::Error: rkyv::rancor::Source)))]
    #[struct_attr(rkyv(bytecheck(bounds(__C: rkyv::validation::ArchiveContext + rkyv::validation::SharedContext, <__C as rkyv::rancor::Fallible>::Error: rkyv::rancor::Source))))]
    Patch {
        #[rkyv(omit_bounds)]
        inner: Box<UrlEncoded<Descriptor>>,
        path: String,
    },

    #[pattern(r"catalog:(?<catalog>.+)?")]
    #[to_file_string(|params| format!("catalog:{}", params.catalog.as_deref().unwrap_or("")))]
    #[to_print_string(|params| DataType::Range.colorize(&format!("catalog:{}", params.catalog.as_deref().unwrap_or(""))))]
    Catalog {
        catalog: Option<String>,
    },

    #[pattern(r"workspace:(?<magic>.*)")]
    #[to_file_string(|params| format!("workspace:{}", serde_plain::to_string(&params.magic).unwrap()))]
    #[to_print_string(|params| DataType::Range.colorize(&format!("workspace:{}", serde_plain::to_string(&params.magic).unwrap())))]
    WorkspaceMagic {
        magic: zpm_semver::RangeKind,
    },

    #[pattern(r"workspace:(?<range>.*)")]
    #[to_file_string(|params| format!("workspace:{}", params.range.to_file_string()))]
    #[to_print_string(|params| DataType::Range.colorize(&format!("workspace:{}", params.range.to_file_string())))]
    WorkspaceSemver {
        range: zpm_semver::Range,
    },

    #[pattern(r"workspace:(?<ident>.*)")]
    #[to_file_string(|params| format!("workspace:{}", params.ident.to_file_string()))]
    #[to_print_string(|params| DataType::Range.colorize(&format!("workspace:{}", params.ident.to_file_string())))]
    WorkspaceIdent {
        ident: Ident,
    },

    #[pattern(r"workspace:(?<path>.*)")]
    #[to_file_string(|params| format!("workspace:{}", params.path.to_file_string()))]
    #[to_print_string(|params| DataType::Range.colorize(&format!("workspace:{}", params.path.to_file_string())))]
    WorkspacePath {
        path: Path,
    },

    #[pattern("(?<git>.*)")]
    #[to_file_string(|params| params.git.to_file_string())]
    #[to_print_string(|params| DataType::Range.colorize(&params.git.to_file_string()))]
    Git {
        git: zpm_git::GitRange,
    },

    #[pattern(r"(?<url>https?://.*(?:/.*|\.tgz|\.tar\.gz))")]
    #[to_file_string(|params| params.url.clone())]
    #[to_print_string(|params| DataType::Range.colorize(&params.url))]
    Url {
        url: String,
    },

    #[pattern(r"(?<tag>.*)")]
    #[to_file_string(|params| params.tag.as_str().to_string())]
    #[to_print_string(|params| DataType::Range.colorize(params.tag.as_str()))]
    AnonymousTag {
        tag: EcoString,
    },

    // We keep this at the end so virtual ranges are listed last when sorted
    #[pattern(r"virtual:(?<inner>.*)#(?<hash>[a-f0-9]*)$")]
    #[to_file_string(|params| format!("virtual:{}#{}", params.inner.to_file_string(), params.hash.to_file_string()))]
    #[to_print_string(|params| format!("{} {}", params.inner.to_print_string(), DataType::Range.colorize(&format!("[{}]", params.hash.mini()))))]
    #[struct_attr(rkyv(serialize_bounds(__S: rkyv::ser::Writer + rkyv::ser::Allocator + rkyv::ser::Sharing, <__S as rkyv::rancor::Fallible>::Error: rkyv::rancor::Source)))]
    #[struct_attr(rkyv(deserialize_bounds(__D: rkyv::de::Pooling, <__D as rkyv::rancor::Fallible>::Error: rkyv::rancor::Source)))]
    #[struct_attr(rkyv(bytecheck(bounds(__C: rkyv::validation::ArchiveContext + rkyv::validation::SharedContext, <__C as rkyv::rancor::Fallible>::Error: rkyv::rancor::Source))))]
    Virtual {
        #[rkyv(omit_bounds)]
        inner: Box<Range>,
        hash: Hash64,
    },
}

impl Range {
    pub fn new_semver(range_str: &str) -> Result<Range, RangeError> {
        let range
            = zpm_semver::Range::from_str(range_str)?;

        Ok(Range::AnonymousSemver(AnonymousSemverRange {range}.into()))
    }

    /// The package the range asks for, when it isn't the one the
    /// dependency is named after (`alias@npm:package@^1.0.0`).
    pub fn alias_ident(&self) -> Option<&Ident> {
        match self {
            Range::RegistrySemver(params) => params.ident.as_ref(),
            Range::RegistryTag(params) => params.ident.as_ref(),
            Range::PypiSpecifier(params) => params.ident.as_ref(),
            Range::PypiTag(params) => params.ident.as_ref(),
            Range::Cargo(params) => params.ident.as_ref(),
            Range::CargoGit(params) => params.ident.as_ref(),
            Range::JsrSemver(params) => params.ident.as_ref(),
            Range::JsrTag(params) => params.ident.as_ref(),
            _ => None,
        }
    }

    fn alias_ident_mut(&mut self) -> Option<&mut Option<Ident>> {
        match self {
            Range::RegistrySemver(params) => Some(&mut params.ident),
            Range::RegistryTag(params) => Some(&mut params.ident),
            Range::PypiSpecifier(params) => Some(&mut params.ident),
            Range::PypiTag(params) => Some(&mut params.ident),
            Range::Cargo(params) => Some(&mut params.ident),
            Range::CargoGit(params) => Some(&mut params.ident),
            Range::JsrSemver(params) => Some(&mut params.ident),
            Range::JsrTag(params) => Some(&mut params.ident),
            _ => None,
        }
    }

    /// Whether the dependency is installed under another name than the one
    /// of the package the range asks for.
    #[inline]
    pub fn is_alias(&self) -> bool {
        self.alias_ident().is_some()
    }

    /// The dependency an alias stands for: the package it asks for, under
    /// its own name.
    pub fn alias_target(&self) -> Option<Descriptor> {
        let ident
            = self.alias_ident()?.clone();

        let mut range
            = self.clone();

        if let Some(alias_ident) = range.alias_ident_mut() {
            *alias_ident = None;
        }

        Some(Descriptor::new(ident, range))
    }

    pub fn inner_descriptor(&self) -> Option<Descriptor> {
        match self {
            Range::Patch(params)
                => Some(params.inner.0.clone()),

            _ => self.alias_target(),
        }
    }

    /**
     * Return the range to store when this range replaces the one a
     * dependency is currently declared with.
     *
     * A `patch:` range tells both which package to use and which changes to
     * apply to it. Upgrading the dependency only changes the former: unless
     * the new range comes with its own patch, the patch of the previous one
     * keeps being applied.
     */
    pub fn replacing(self, previous_range: &Range) -> Range {
        match previous_range {
            Range::Patch(previous_params) if !matches!(self, Range::Patch(_)) => {
                let previous_inner
                    = &previous_params.inner.0;

                let inner
                    = Descriptor::new_bound(previous_inner.ident.clone(), self.replacing(&previous_inner.range), previous_inner.parent.clone());

                Range::Patch(PatchRange {
                    inner: Box::new(UrlEncoded::new(inner)),
                    path: previous_params.path.clone(),
                })
            },

            _ => self,
        }
    }

    /// Whether the range says where a package is rather than which one of a
    /// registry to pick, which doesn't tell which ecosystem the package is
    /// of (cf `Range::Qualified`).
    pub fn is_location(&self) -> bool {
        matches!(self, Range::Link(_) | Range::Portal(_) | Range::Exec(_) | Range::Tarball(_) | Range::Folder(_) | Range::Git(_) | Range::Url(_))
    }

    /// The range without the ecosystem it may be qualified with (cf
    /// `Range::Qualified`), which tells where the package is.
    pub fn unqualified_range(&self) -> &Range {
        match self {
            Range::Qualified(params) => &params.inner,
            _ => self,
        }
    }

    pub fn physical_range(&self) -> &Range {
        if let Range::Virtual(params) = self {
            params.inner.physical_range()
        } else {
            self
        }
    }

    pub fn is_workspace(&self) -> bool {
        matches!(self, Range::WorkspaceMagic(_) | Range::WorkspaceSemver(_) | Range::WorkspaceIdent(_) | Range::WorkspacePath(_))
    }

    pub fn to_anonymous_range(&self) -> Range {
        match self {
            // Aliases (`npm:name@range`) must keep the name they point to
            Range::RegistrySemver(params) if params.ident.is_none() => {
                Range::AnonymousSemver(AnonymousSemverRange {range: params.range.clone()})
            },

            Range::RegistryTag(params) if params.ident.is_none() => {
                Range::AnonymousTag(AnonymousTagRange {tag: params.tag.clone()})
            },

            _ => self.clone(),
        }
    }

    pub fn to_semver_range(&self) -> Option<zpm_semver::Range> {
        match self {
            Range::AnonymousSemver(params) => {
                Some(params.range.clone())
            },

            Range::RegistrySemver(params) => {
                Some(params.range.clone())
            },

            Range::JsrSemver(params) => {
                Some(params.range.clone())
            },

            _ => None,
        }
    }

    pub fn registry(&self, default_ident: &Ident) -> Registry {
        match self {
            Range::AnonymousSemver(_) => {
                Registry::Npm(default_ident.clone())
            },

            Range::RegistrySemver(params) => {
                Registry::Npm(params.ident.clone().unwrap_or_else(|| default_ident.clone()))
            },

            Range::JsrSemver(params) => {
                let ident = params.ident.as_ref()
                    .unwrap_or(default_ident);
                let registry_ident = ident.scope().map_or_else(
                    || Ident::new(format!("@jsr/{}", ident.name())),
                    |scope| Ident::new(format!("@jsr/{}__{}", scope.trim_start_matches('@'), ident.name())),
                );
                Registry::Npm(registry_ident)
            },

            Range::WorkspaceMagic(_) | Range::WorkspaceSemver(_) => {
                Registry::Workspace(default_ident.clone())
            },

            Range::WorkspaceIdent(params) => {
                Registry::Workspace(params.ident.clone())
            },

            _ => Registry::None,
        }
    }

    pub fn to_peer_range(&self) -> Result<PeerRange, RangeError> {
        match self {
            Range::AnonymousSemver(params) => {
                Ok(PeerRange::Semver(SemverPeerRange {range: params.range.clone()}))
            },

            Range::RegistrySemver(params) => {
                Ok(PeerRange::Semver(SemverPeerRange {range: params.range.clone()}))
            },

            Range::JsrSemver(params) => {
                Ok(PeerRange::Semver(SemverPeerRange {range: params.range.clone()}))
            },

            _ => {
                Err(RangeError::PeerRangeError(self.to_file_string()))
            },
        }
    }
}

#[cfg(test)]
mod tests {
    use rstest::rstest;
    use zpm_utils::FromFileString;

    use super::*;

    /// Serializing a range and parsing the result back must give the very
    /// same range - in particular, a `file:` range whose path can't stand on
    /// its own has to keep its protocol, or it parses back as a Git range.
    #[rstest]
    #[case("file:ui/kit")]
    #[case("file:lib/kit")]
    #[case("file:a/b.tgz")]
    #[case("file:C:/x/kit")]
    #[case("./kit")]
    #[case("../kit")]
    #[case("/abs/kit")]
    #[case("./kit.tgz")]
    #[case("../kit.tgz")]
    #[case("npm:^1.0.0")]
    #[case("portal:./vendor/kit")]
    #[case("link:./vendor/kit")]
    #[case("cargo:^1.2")]
    #[case("cargo:*")]
    #[case("cargo:serde_json@~1.0.100")]
    #[case("cargo:>=1.0, <3#features=derive,std&default-features=false")]
    #[case("cargo:openssl-src@^300#default-features=false")]
    #[case("cargo:git+https://github.com/user/repo.git")]
    #[case("cargo:git+ssh://git@example.org/user/repo.git?branch=feat%2Fa#features=derive,std")]
    #[case("cargo:foo@git+ssh://git@example.org/user/repo.git?rev=abcdef#version=^1.2&default-features=false")]
    fn test_range_value_roundtrip(#[case] str: &str) {
        let range
            = Range::from_file_string(str).unwrap();

        let reparsed
            = Range::from_file_string(&range.to_file_string()).unwrap();

        assert_eq!(range, reparsed, "{str} became {}", range.to_file_string());
    }

    #[rstest]
    #[case("cargo:1.2", None, "^1.2", None)]
    #[case("cargo:", None, "*", None)]
    #[case("cargo:serde@1#features=std,derive", Some("serde"), "^1", Some("features=derive,std"))]
    #[case("cargo:0.3.1#default-features=false", None, "^0.3.1", Some("default-features=false"))]
    fn test_cargo_ranges(#[case] str: &str, #[case] ident: Option<&str>, #[case] requirement: &str, #[case] parameters: Option<&str>) {
        let Range::Cargo(params) = Range::from_file_string(str).unwrap() else {
            panic!("{str} isn't a Cargo range");
        };

        assert_eq!(params.ident, ident.map(Ident::new));
        assert_eq!(params.requirement.to_file_string(), requirement);
        assert_eq!(params.parameters.map(|parameters| parameters.to_file_string()).as_deref(), parameters);
    }

    #[rstest]
    #[case("cargo:git+https://github.com/user/repo", None, None, None)]
    #[case("cargo:git+ssh://git@example.org/user/repo", None, None, None)]
    #[case("cargo:foo@git+ssh://git@example.org/user/repo#version=1", Some("foo"), Some("^1"), None)]
    #[case("cargo:git+https://github.com/user/repo#version=>=1, <3&features=std,derive", None, Some(">=1, <3"), Some("features=derive,std"))]
    #[case("cargo:git+https://github.com/user/repo#features=std", None, None, Some("features=std"))]
    fn test_cargo_git_ranges(#[case] str: &str, #[case] ident: Option<&str>, #[case] requirement: Option<&str>, #[case] parameters: Option<&str>) {
        let Range::CargoGit(params) = Range::from_file_string(str).unwrap() else {
            panic!("{str} isn't the range of a crate of a git repository");
        };

        assert_eq!(params.ident, ident.map(Ident::new));
        assert_eq!(params.requirement.map(|requirement| requirement.to_file_string()).as_deref(), requirement);
        assert_eq!(params.parameters.map(|parameters| parameters.to_file_string()).as_deref(), parameters);
    }

    #[rstest]
    #[case("cargo:^1#optional")]
    #[case("cargo:^1#features=dep:serde")]
    #[case("cargo:1.2.3 || 2")]
    fn test_invalid_cargo_ranges(#[case] str: &str) {
        assert!(!matches!(Range::from_file_string(str), Ok(Range::Cargo(_))), "{str} parsed as a Cargo range");
    }

    #[test]
    fn test_cargo_resolution() {
        let descriptor
            = Descriptor::new(Ident::new("serde"), Range::from_file_string("cargo:^1").unwrap());

        // The locators of the crates of the registry name them only if
        // they're installed under another name
        assert_eq!(descriptor.resolve_with(crate::Reference::from_file_string("cargo:serde@1.0.0").unwrap()).reference.to_file_string(), "cargo:1.0.0");
        assert_eq!(descriptor.resolve_with(crate::Reference::from_file_string("cargo:serde_json@1.0.0").unwrap()).reference.to_file_string(), "cargo:serde_json@1.0.0");
    }

    #[test]
    fn test_cargo_alias() {
        let descriptor
            = Descriptor::new(Ident::new("ssl"), Range::from_file_string("cargo:openssl@^0.10#features=vendored").unwrap());

        assert_eq!(descriptor.range.alias_target().unwrap().to_file_string(), "openssl@cargo:^0.10#features=vendored");
        assert_eq!(descriptor.range.to_anonymous_range().to_file_string(), "cargo:openssl@^0.10#features=vendored");
    }

    #[rstest]
    #[case("file:ui/kit", "file:ui/kit")]
    #[case("file:a/b.tgz", "file:a/b.tgz")]
    #[case("file:./kit", "./kit")]
    #[case("file:../kit", "../kit")]
    #[case("file:/abs/kit", "/abs/kit")]
    fn test_path_range_serialization(#[case] str: &str, #[case] expected: &str) {
        assert_eq!(Range::from_file_string(str).unwrap().to_file_string(), expected);
    }

    #[rstest]
    #[case("file:ui/kit")]
    #[case("file:lib/kit")]
    #[case("./kit")]
    fn test_folder_ranges_stay_folders(#[case] str: &str) {
        let range
            = Range::from_file_string(str).unwrap();

        assert!(matches!(range, Range::Folder(_)), "{str} parsed as {range:?}");
        assert!(matches!(Range::from_file_string(&range.to_file_string()).unwrap(), Range::Folder(_)));
    }

    #[rstest]
    // Regular ranges are simply replaced
    #[case("^2.0.0", "^1.0.0", "^2.0.0")]
    #[case("^2.0.0", "npm:foo@^1.0.0", "^2.0.0")]
    // Patched ranges keep their patch
    #[case("^2.0.0", "patch:foo@^1.0.0#./foo.patch", "patch:foo@^2.0.0#./foo.patch")]
    #[case("npm:^2.0.0", "patch:foo@npm%3A1.0.0#~/.yarn/patches/foo.patch", "patch:foo@npm%3A^2.0.0#~/.yarn/patches/foo.patch")]
    #[case("latest", "patch:foo@^1.0.0#./foo.patch", "patch:foo@latest#./foo.patch")]
    // ... including when a patch is applied on top of another one
    #[case("^2.0.0", "patch:foo@patch%3Afoo%40%5E1.0.0%23./a.patch#./b.patch", "patch:foo@patch%3Afoo%40%5E2.0.0%23./a.patch#./b.patch")]
    // A range that comes with its own patch replaces the previous one
    #[case("patch:foo@^2.0.0#./new.patch", "patch:foo@^1.0.0#./old.patch", "patch:foo@^2.0.0#./new.patch")]
    fn test_range_replacing(#[case] new_range: &str, #[case] previous_range: &str, #[case] expected: &str) {
        let new_range
            = Range::from_file_string(new_range).unwrap();
        let previous_range
            = Range::from_file_string(previous_range).unwrap();
        let expected
            = Range::from_file_string(expected).unwrap();

        assert_eq!(new_range.replacing(&previous_range), expected);
    }

    #[rstest]
    #[case("^1.0.0", "foo@^1.0.0")]
    #[case("npm:bar@^1.0.0", "foo@npm:bar@^1.0.0")]
    #[case("patch:foo@^1.0.0#./foo.patch", "foo@^1.0.0")]
    #[case("patch:foo@npm%3Abar@^1.0.0#./foo.patch", "foo@npm:bar@^1.0.0")]
    #[case("patch:foo@patch%3Afoo%40%5E1.0.0%23./a.patch#./b.patch", "foo@^1.0.0")]
    fn test_descriptor_unpatched(#[case] range: &str, #[case] expected: &str) {
        let descriptor
            = Descriptor::new(Ident::new("foo"), Range::from_file_string(range).unwrap());
        let expected
            = Descriptor::from_file_string(expected).unwrap();

        assert_eq!(descriptor.unpatched(), &expected);
    }
}
