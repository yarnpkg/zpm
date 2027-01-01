use std::hash::Hash;

use rkyv::Archive;
use zpm_macro_enum::zpm_enum;
use zpm_utils::{DataType, Hash64, Path, ToFileString, UrlEncoded};

use super::{EcosystemName, Ident, Locator};

fn format_patch(inner: &UrlEncoded<Locator>, path: &str, checksum: &Option<Hash64>) -> String {
    match checksum {
        Some(checksum) => format!("patch:{}#{}&checksum={}", inner.to_file_string(), path, checksum.to_file_string()),
        None => format!("patch:{}#{}", inner.to_file_string(), path),
    }
}

fn format_registry(ident: &Ident, version: &zpm_semver::Version, url: Option<&String>) -> String {
    match url {
        Some(url) => format!("npm:{}@{}#{}", ident.to_file_string(), version.to_file_string(), url.to_file_string()),
        None => format!("npm:{}@{}", ident.to_file_string(), version.to_file_string()),
    }
}

fn format_pypi(version: &crate::PypiVersion, url: Option<&String>) -> String {
    match url {
        Some(url) => format!("pypi:{}#{}", version.to_file_string(), url.to_file_string()),
        None => format!("pypi:{}", version.to_file_string()),
    }
}

fn format_pypi_registry(ident: &Ident, version: &crate::PypiVersion, url: Option<&String>) -> String {
    match url {
        Some(url) => format!("pypi:{}@{}#{}", ident.to_file_string(), version.to_file_string(), url.to_file_string()),
        None => format!("pypi:{}@{}", ident.to_file_string(), version.to_file_string()),
    }
}

fn format_cargo(ident: Option<&Ident>, version: &crate::CargoVersion) -> String {
    match ident {
        Some(ident) => format!("cargo:{}@{}", ident.to_file_string(), version.to_file_string()),
        None => format!("cargo:{}", version.to_file_string()),
    }
}

fn format_cargo_git(source: &crate::CargoGitSource, commit: &str, version: &crate::CargoVersion) -> String {
    format!("cargo:{}#commit={}&version={}", source.to_file_string(), commit, version.to_file_string())
}

fn format_local(protocol: &str, path: &str, hash: &Option<Hash64>) -> String {
    match hash {
        Some(hash) => format!("{}:{}#{}", protocol, path, hash.to_file_string()),
        None => format!("{}:{}", protocol, path),
    }
}

fn format_workspace_path(path: &Path) -> String {
    if path.is_empty() {
        "workspace:.".to_string()
    } else {
        format!("workspace:{}", path.to_file_string())
    }
}

#[derive(thiserror::Error, Clone, Debug)]
pub enum ReferenceError {
    #[error("Invalid reference: {0}")]
    SyntaxError(String),
}

#[zpm_enum(error = ReferenceError, or_else = |s| Err(ReferenceError::SyntaxError(s.to_string())))]
#[derive(Clone, Debug, PartialEq, Eq, Hash, PartialOrd, Ord, Archive, rkyv::Serialize, rkyv::Deserialize)]
#[rkyv(derive(PartialEq, Eq, PartialOrd, Ord, Hash))]
#[derive_variants(Clone, Debug, PartialEq, Eq, Hash, PartialOrd, Ord, Archive, rkyv::Serialize, rkyv::Deserialize)]
#[variant_struct_attr(rkyv(derive(PartialEq, Eq, PartialOrd, Ord, Hash)))]
pub enum Reference {
    #[pattern(r"builtin:(?<version>.*)")]
    #[to_file_string(|params| format!("builtin:{}", params.version.to_file_string()))]
    #[to_print_string(|params| DataType::Reference.colorize(&format!("builtin:{}", params.version.to_file_string())))]
    Builtin {
        version: zpm_semver::Version,
    },

    #[pattern(r"npm:(?<version>.*)")]
    #[to_file_string(|params| format!("npm:{}", params.version.to_file_string()))]
    #[to_print_string(|params| DataType::Reference.colorize(&format!("npm:{}", params.version.to_file_string())))]
    Shorthand {
        version: zpm_semver::Version,
    },

    #[pattern(r"npm:(?<ident>(?:@[^#@]+/)?[^#@]+)@(?<version>[^#]*)(?:#(?<url>.*))?")]
    #[to_file_string(|params| format_registry(&params.ident, &params.version, params.url.as_deref()))]
    #[to_print_string(|params| DataType::Reference.colorize(&format_registry(&params.ident, &params.version, params.url.as_deref())))]
    Registry {
        ident: Ident,
        version: zpm_semver::Version,
        url: Option<UrlEncoded<String>>,
    },

    #[pattern(r"pypi:(?<version>[^#]*)(?:#(?<url>.*))?")]
    #[to_file_string(|params| format_pypi(&params.version, params.url.as_deref()))]
    #[to_print_string(|params| DataType::Reference.colorize(&format_pypi(&params.version, params.url.as_deref())))]
    PypiShorthand {
        version: crate::PypiVersion,
        url: Option<UrlEncoded<String>>,
    },

    #[pattern(r"pypi:(?<ident>(?:@[^#@]+/)?[^#@]+)@(?<version>[^#]*)(?:#(?<url>.*))?")]
    #[to_file_string(|params| format_pypi_registry(&params.ident, &params.version, params.url.as_deref()))]
    #[to_print_string(|params| DataType::Reference.colorize(&format_pypi_registry(&params.ident, &params.version, params.url.as_deref())))]
    PypiRegistry {
        ident: Ident,
        version: crate::PypiVersion,
        url: Option<UrlEncoded<String>>,
    },

    /// A crate from crates.io.
    #[pattern(r"cargo:(?<version>[^#@]*)")]
    #[to_file_string(|params| format_cargo(None, &params.version))]
    #[to_print_string(|params| DataType::Reference.colorize(&format_cargo(None, &params.version)))]
    CargoShorthand {
        version: crate::CargoVersion,
    },

    /// A crate from crates.io, installed under another name.
    #[pattern(r"cargo:(?<ident>[^#@]+)@(?<version>[^#@]*)")]
    #[to_file_string(|params| format_cargo(Some(&params.ident), &params.version))]
    #[to_print_string(|params| DataType::Reference.colorize(&format_cargo(Some(&params.ident), &params.version)))]
    CargoRegistry {
        ident: Ident,
        version: crate::CargoVersion,
    },

    /// A crate from a git repository. The repository can have several, so its
    /// name matters; the locators of the crates are always named after them.
    /// The version is the one it has at this commit.
    #[pattern(r"cargo:(?<source>git\+[^#]+)#commit=(?<commit>[a-f0-9]{40,64})&version=(?<version>[^#&]+)")]
    #[to_file_string(|params| format_cargo_git(&params.source, &params.commit, &params.version))]
    #[to_print_string(|params| DataType::Reference.colorize(&format_cargo_git(&params.source, &params.commit, &params.version)))]
    CargoGit {
        source: crate::CargoGitSource,
        commit: String,
        version: crate::CargoVersion,
    },

    #[pattern(r"file:(?<path>.*\.(?:tgz|tar\.gz))(?:#(?<hash>[a-f0-9]*))?")]
    #[to_file_string(|params| format_local("file", &params.path, &params.hash))]
    #[to_print_string(|params| DataType::Reference.colorize(&format_local("file", &params.path, &params.hash)))]
    Tarball {
        path: String,
        hash: Option<Hash64>,
    },

    #[pattern(r"file:(?<path>.*?)(?:#(?<hash>[a-f0-9]*))?")]
    #[to_file_string(|params| format_local("file", &params.path, &params.hash))]
    #[to_print_string(|params| DataType::Reference.colorize(&format_local("file", &params.path, &params.hash)))]
    Folder {
        path: String,
        hash: Option<Hash64>,
    },

    #[pattern(r"link:(?<path>.*)")]
    #[to_file_string(|params| format!("link:{}", params.path))]
    #[to_print_string(|params| DataType::Reference.colorize(&format!("link:{}", params.path)))]
    Link {
        path: String,
    },

    #[pattern(r"portal:(?<path>.*?)(?:#(?<hash>[a-f0-9]*))?")]
    #[to_file_string(|params| format_local("portal", &params.path, &params.hash))]
    #[to_print_string(|params| DataType::Reference.colorize(&format_local("portal", &params.path, &params.hash)))]
    Portal {
        path: String,

        /// Hash of the portal target's manifest. Portals aren't
        /// copied, but their manifest feeds the resolution, so the
        /// locator must change when it does.
        hash: Option<Hash64>,
    },

    #[pattern(r"exec:(?<path>.*?)(?:#(?<hash>[a-f0-9]*))?")]
    #[to_file_string(|params| format_local("exec", &params.path, &params.hash))]
    #[to_print_string(|params| DataType::Reference.colorize(&format_local("exec", &params.path, &params.hash)))]
    Exec {
        path: String,
        hash: Option<Hash64>,
    },

    /// A package of an ecosystem, resolved from an `ecosystem:` range (cf
    /// `Range::Qualified`); its dependencies are about the same ecosystem.
    #[pattern(r"ecosystem:(?<ecosystem>[a-z]+)/(?<inner>.*)$")]
    #[to_file_string(|params| format!("ecosystem:{}/{}", params.ecosystem.to_file_string(), params.inner.to_file_string()))]
    #[to_print_string(|params| DataType::Reference.colorize(&format!("ecosystem:{}/{}", params.ecosystem.to_file_string(), params.inner.to_file_string())))]
    #[struct_attr(rkyv(serialize_bounds(__S: rkyv::ser::Writer + rkyv::ser::Allocator + rkyv::ser::Sharing, <__S as rkyv::rancor::Fallible>::Error: rkyv::rancor::Source)))]
    #[struct_attr(rkyv(deserialize_bounds(__D: rkyv::de::Pooling, <__D as rkyv::rancor::Fallible>::Error: rkyv::rancor::Source)))]
    #[struct_attr(rkyv(bytecheck(bounds(__C: rkyv::validation::ArchiveContext + rkyv::validation::SharedContext, <__C as rkyv::rancor::Fallible>::Error: rkyv::rancor::Source))))]
    Qualified {
        ecosystem: EcosystemName,
        #[rkyv(omit_bounds)]
        inner: Box<Reference>,
    },

    #[pattern(r"patch:(?<inner>.*)#(?<path>.*?)(?:&checksum=(?<checksum>[a-f0-9]*))?$")]
    #[to_file_string(|params| format_patch(&params.inner, &params.path, &params.checksum))]
    #[to_print_string(|params| DataType::Reference.colorize(&format_patch(&params.inner, &params.path, &params.checksum)))]
    #[struct_attr(rkyv(serialize_bounds(__S: rkyv::ser::Writer + rkyv::ser::Allocator + rkyv::ser::Sharing, <__S as rkyv::rancor::Fallible>::Error: rkyv::rancor::Source)))]
    #[struct_attr(rkyv(deserialize_bounds(__D: rkyv::de::Pooling, <__D as rkyv::rancor::Fallible>::Error: rkyv::rancor::Source)))]
    #[struct_attr(rkyv(bytecheck(bounds(__C: rkyv::validation::ArchiveContext + rkyv::validation::SharedContext, <__C as rkyv::rancor::Fallible>::Error: rkyv::rancor::Source))))]
    Patch {
        #[rkyv(omit_bounds)]
        inner: Box<UrlEncoded<Locator>>,
        path: String,
        checksum: Option<Hash64>,
    },

    #[pattern(r"virtual:(?<hash>[a-f0-9]*)#(?<inner>.*)$")]
    #[to_file_string(|params| format!("virtual:{}#{}", params.hash.to_file_string(), params.inner.to_file_string()))]
    #[to_print_string(|params| format!("{} {}", params.inner.to_print_string(), DataType::Reference.colorize(&format!("[{}]", params.hash.mini()))))]
    #[struct_attr(rkyv(serialize_bounds(__S: rkyv::ser::Writer + rkyv::ser::Allocator + rkyv::ser::Sharing, <__S as rkyv::rancor::Fallible>::Error: rkyv::rancor::Source)))]
    #[struct_attr(rkyv(deserialize_bounds(__D: rkyv::de::Pooling, <__D as rkyv::rancor::Fallible>::Error: rkyv::rancor::Source)))]
    #[struct_attr(rkyv(bytecheck(bounds(__C: rkyv::validation::ArchiveContext + rkyv::validation::SharedContext, <__C as rkyv::rancor::Fallible>::Error: rkyv::rancor::Source))))]
    Virtual {
        #[rkyv(omit_bounds)]
        inner: Box<Reference>,
        hash: Hash64,
    },

    #[pattern(r"workspace:(?<ident>.*)")]
    #[to_file_string(|params| format!("workspace:{}", params.ident.to_file_string()))]
    #[to_print_string(|params| DataType::Reference.colorize(&format!("workspace:{}", params.ident.to_file_string())))]
    WorkspaceIdent {
        ident: Ident,
    },

    #[pattern(r"workspace:(?<path>.*)")]
    #[to_file_string(|params| format_workspace_path(&params.path))]
    #[to_print_string(|params| DataType::Reference.colorize(&format_workspace_path(&params.path)))]
    WorkspacePath {
        path: Path,
    },

    // Berry doesn't prefix Git locators with a protocol; we accept the URL
    // shapes it writes in its lockfiles. The `git://` transport must be
    // checked before our own `git:` prefix, which would otherwise match it.
    #[pattern(r"(?<git>git://.*#.*)")]
    #[pattern(r"git:(?<git>.*)")]
    #[pattern(r"(?<git>https?://.*\.git#.*)")]
    #[pattern(r"(?<git>(?:git\+[^:#]+|ssh)://.*#.*)")]
    #[pattern(r"(?<git>git@[^#]+#.*)")]
    #[to_file_string(|params| format!("git:{}", params.git.to_file_string()))]
    #[to_print_string(|params| DataType::Reference.colorize(&format!("git:{}", params.git.to_file_string())))]
    Git {
        git: zpm_git::GitReference,
    },

    #[pattern(r"(?<url>https?://.*(?:/.*|\.tgz|\.tar\.gz))")]
    #[to_file_string(|params| params.url.clone())]
    #[to_print_string(|params| DataType::Reference.colorize(&params.url))]
    Url {
        url: String,
    },
}

impl Reference {
    /// The reference to use when the package it comes with is installed
    /// under another name (cf `Range::alias_target`): unlike the shorthand
    /// ones, it must say which package it is about. Only the packages
    /// coming from registries can be aliased.
    pub fn aliasing(&self, ident: &Ident) -> Option<Reference> {
        match self {
            Reference::Shorthand(params) => Some(RegistryReference {
                ident: ident.clone(),
                version: params.version.clone(),
                url: None,
            }.into()),

            Reference::PypiShorthand(params) => Some(PypiRegistryReference {
                ident: ident.clone(),
                version: params.version.clone(),
                url: params.url.clone(),
            }.into()),

            Reference::CargoShorthand(params) => Some(CargoRegistryReference {
                ident: ident.clone(),
                version: params.version.clone(),
            }.into()),

            // Those already name their package. Urls are the tarballs of
            // registries that don't follow the conventional layout, as
            // found in old lockfiles.
            Reference::Registry(_) | Reference::PypiRegistry(_) | Reference::CargoRegistry(_) | Reference::Url(_)
                => Some(self.clone()),

            _ => None,
        }
    }

    pub fn must_bind(&self) -> bool {
        // Keep this implementation in sync w/ Range::must_bind

        if let Reference::Patch(params) = self {
            return params.inner.0.reference.must_bind() || (params.path.as_str() != "<builtin>" && !params.path.as_str().starts_with("~/"));
        }

        matches!(self.unqualified_reference(), Reference::Link(_) | Reference::Portal(_) | Reference::Tarball(_) | Reference::Folder(_) | Reference::Exec(_))
    }

    /// The reference without the ecosystem it may be qualified with (cf
    /// `Reference::Qualified`), which tells where the package is.
    pub fn unqualified_reference(&self) -> &Reference {
        match self {
            Reference::Qualified(params) => &params.inner,
            _ => self,
        }
    }

    pub fn is_workspace_reference(&self) -> bool {
        matches!(&self, Reference::WorkspaceIdent(_) | Reference::WorkspacePath(_))
    }

    pub fn is_disk_reference(&self) -> bool {
        matches!(self.unqualified_reference(), Reference::WorkspaceIdent(_) | Reference::WorkspacePath(_) | Reference::Portal(_) | Reference::Link(_))
    }

    pub fn is_virtual_reference(&self) -> bool {
        matches!(&self, Reference::Virtual(_))
    }

    pub fn is_portal(&self) -> bool {
        matches!(self.unqualified_reference(), Reference::Portal(_))
    }

    pub fn is_link(&self) -> bool {
        matches!(self.unqualified_reference(), Reference::Link(_))
    }

    pub fn inner_locator(&self) -> Option<&Locator> {
        // Keep this implementation in sync w/ Range::inner_descriptor

        match self {
            Reference::Patch(params) => {
                Some(&params.inner.0)
            },

            _ => {
                None
            },
        }
    }

    pub fn physical_reference(&self) -> &Reference {
        if let Reference::Virtual(params) = self {
            params.inner.physical_reference()
        } else {
            self
        }
    }

    pub fn slug(&self) -> String {
        match self {
            Reference::Builtin(params) => {
                format!("builtin-{}", params.version.to_file_string())
            },

            Reference::Shorthand(params) => {
                format!("npm-{}", params.version.to_file_string())
            },

            Reference::Git(_) => {
                "git".to_string()
            },

            Reference::Registry(params) => {
                format!("npm-{}", params.version.to_file_string())
            },

            Reference::PypiShorthand(params) => {
                format!("pypi-{}", params.version.to_file_string())
            },

            Reference::PypiRegistry(params) => {
                format!("pypi-{}", params.version.to_file_string())
            },

            Reference::CargoShorthand(params) => {
                format!("cargo-{}", params.version.to_file_string())
            },

            Reference::CargoRegistry(params) => {
                format!("cargo-{}", params.version.to_file_string())
            },

            Reference::CargoGit(params) => {
                format!("cargo-{}-{}", params.version.to_file_string(), &params.commit[..7])
            },

            Reference::Tarball(_) => {
                "file".to_string()
            },

            Reference::Folder(_) => {
                "file".to_string()
            },

            Reference::Link(_) => {
                "link".to_string()
            },

            Reference::Patch(_) => {
                "patch".to_string()
            },

            Reference::Qualified(params) => {
                format!("{}-{}", params.ecosystem.to_file_string(), params.inner.slug())
            },

            Reference::Portal(_) => {
                "portal".to_string()
            },

            Reference::Exec(_) => {
                "exec".to_string()
            },

            Reference::Url(_) => {
                "url".to_string()
            },

            Reference::Virtual(_) => {
                "virtual".to_string()
            },

            Reference::WorkspaceIdent(_) => {
                "workspace".to_string()
            },

            Reference::WorkspacePath(_) => {
                "workspace".to_string()
            },
        }
    }
}

#[test]
fn test_patch_references_preserve_path_and_checksum() {
    use zpm_utils::FromFileString;

    for checksum in [None, Some(Hash64::from_data(b"patch contents"))] {
        let reference: Reference = PatchReference {
            inner: Box::new(UrlEncoded::new(crate::Locator::from_file_string("pkg@npm:1.0.0").unwrap())),
            path: "~/patches/pkg.patch".to_string(),
            checksum,
        }.into();

        let serialized
            = reference.to_file_string();

        assert_eq!(Reference::from_file_string(&serialized).unwrap(), reference);
    }
}

#[cfg(test)]
mod tests {
    use rstest::rstest;
    use zpm_git::GitSource;
    use zpm_utils::{FromFileString, ToFileString};

    use super::Reference;

    const COMMIT: &str = "0123456789abcdef0123456789abcdef01234567";

    /// Git locators as Berry writes them in its lockfiles: it normalizes
    /// `git+https:`, `github:` and GitHub `git://` URLs to `https:` before
    /// writing them, but keeps the other transports as-is.
    #[rstest]
    #[case("git://github.com/user/repo.git#commit={c}", "git:github:user/repo#commit={c}")]
    #[case("git://example.com/user/repo.git#commit={c}", "git:git://example.com/user/repo.git#commit={c}")]
    #[case("git://example.com/user/repo.git#workspace=pkg&commit={c}", "git:git://example.com/user/repo.git#commit={c}&workspace=pkg")]
    #[case("git+ssh://git@github.com/user/repo.git#commit={c}", "git:github:user/repo#commit={c}")]
    #[case("git+ssh://git@example.com/user/repo.git#commit={c}", "git:git+ssh://git@example.com/user/repo.git#commit={c}")]
    #[case("git+ssh://git@example.com:2222/user/repo.git#workspace=pkg&commit={c}", "git:git+ssh://git@example.com:2222/user/repo.git#commit={c}&workspace=pkg")]
    #[case("git+https://github.com/user/repo.git#commit={c}", "git:github:user/repo#commit={c}")]
    #[case("git+http://example.com/user/repo.git#commit={c}", "git:git+http://example.com/user/repo.git#commit={c}")]
    #[case("git+file:///srv/repo.git#commit={c}", "git:git+file:///srv/repo.git#commit={c}")]
    #[case("https://github.com/user/repo.git#commit={c}", "git:github:user/repo#commit={c}")]
    #[case("https://example.com/user/repo.git#workspace=pkg&commit={c}", "git:https://example.com/user/repo.git#commit={c}&workspace=pkg")]
    #[case("http://example.com/user/repo.git#commit={c}", "git:http://example.com/user/repo.git#commit={c}")]
    #[case("ssh://git@github.com/user/repo.git#commit={c}", "git:ssh://git@github.com/user/repo.git#commit={c}")]
    #[case("ssh://git@example.com/user/repo.git#commit={c}", "git:ssh://git@example.com/user/repo.git#commit={c}")]
    #[case("git@github.com:user/repo.git#commit={c}", "git:github:user/repo#commit={c}")]
    #[case("git@example.com:user/repo.git#commit={c}", "git:git@example.com:user/repo.git#commit={c}")]
    fn test_berry_git_references(#[case] berry: &str, #[case] expected: &str) {
        let berry
            = berry.replace("{c}", COMMIT);
        let expected
            = expected.replace("{c}", COMMIT);

        let reference
            = Reference::from_file_string(&berry).unwrap();

        assert_eq!(reference.to_file_string(), expected);

        // What we write back must parse into the very same reference
        assert_eq!(Reference::from_file_string(&expected).unwrap(), reference);
    }

    #[rstest]
    #[case("cargo:1.0.219", "cargo-1.0.219")]
    #[case("cargo:300.5.0+3.5.0", "cargo-300.5.0+3.5.0")]
    #[case("cargo:openssl-src@300.5.0+3.5.0", "cargo-300.5.0+3.5.0")]
    fn test_cargo_references(#[case] str: &str, #[case] slug: &str) {
        let reference
            = Reference::from_file_string(str).unwrap();

        assert!(matches!(reference, Reference::CargoShorthand(_) | Reference::CargoRegistry(_)));
        assert_eq!(reference.to_file_string(), str);
        assert_eq!(reference.slug(), slug);
    }

    #[rstest]
    #[case("cargo:git+https://github.com/user/repo.git#commit={c}&version=1.0.0", "cargo-1.0.0-0123456")]
    #[case("cargo:git+ssh://git@example.org/user/repo?branch=feat%2Fa#commit={c}&version=300.5.0+3.5.0", "cargo-300.5.0+3.5.0-0123456")]
    fn test_cargo_git_references(#[case] str: &str, #[case] slug: &str) {
        let str
            = str.replace("{c}", COMMIT);

        let reference
            = Reference::from_file_string(&str).unwrap();

        assert!(matches!(reference, Reference::CargoGit(_)));
        assert_eq!(reference.to_file_string(), str);
        assert_eq!(reference.slug(), slug);
    }

    #[test]
    fn test_cargo_reference_aliasing() {
        let reference
            = Reference::from_file_string("cargo:0.10.73").unwrap();

        assert_eq!(reference.aliasing(&crate::Ident::new("openssl")).unwrap().to_file_string(), "cargo:openssl@0.10.73");
    }

    #[rstest]
    #[case("cargo:^1.0.0")]
    #[case("cargo:1.0")]
    #[case("cargo:git+https://github.com/user/repo.git")]
    #[case("cargo:git+https://github.com/user/repo.git#commit=abcdef&version=1.0.0")]
    fn test_cargo_references_are_pinned(#[case] str: &str) {
        assert!(Reference::from_file_string(str).is_err());
    }

    #[test]
    fn test_git_transport_keeps_its_scheme() {
        let Reference::Git(params) = Reference::from_file_string(&format!("git://example.com/user/repo.git#commit={COMMIT}")).unwrap() else {
            panic!("Expected a Git reference");
        };

        assert_eq!(params.git.repo, GitSource::Url("git://example.com/user/repo.git".to_string()));
        assert_eq!(params.git.commit, COMMIT);
    }

    /// Git locators must be pinned to a commit; ranges stay ranges.
    #[rstest]
    #[case("git://example.com/user/repo.git#tag=v1.0.0")]
    #[case("git://example.com/user/repo.git#head=main")]
    #[case("git+ssh://git@example.com/user/repo.git#workspace=pkg")]
    #[case("ssh://git@example.com/user/repo.git")]
    #[case("git@example.com:user/repo.git")]
    fn test_unpinned_git_urls_are_not_references(#[case] str: &str) {
        assert!(Reference::from_file_string(str).is_err());
    }
}
