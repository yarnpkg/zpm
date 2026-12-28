use std::collections::{BTreeMap, BTreeSet};

use futures::{future::BoxFuture, FutureExt};
use wax::{Glob, Program};
use zpm_formats::{iter_ext::IterExt, tar, tar_iter};
use zpm_macro_enum::zpm_enum;
use zpm_primitives::{AnonymousSemverRange, AnonymousTagRange, BuiltinRange, CargoRange, CargoRangeParameters, CargoRequirement, Descriptor, EcosystemName, FolderRange, Ident, JsrSemverRange, JsrTagRange, Locator, PypiRangeParameters, PypiSpecifierRange, PypiTagRange, Range, RegistrySemverRange, RegistryTagRange, TarballRange, WorkspaceMagicRange, WorkspaceSemverRange};
use zpm_semver::RangeKind;
use zpm_utils::{DataType, FromFileString, Path, ToFileString, ToHumanString};

use crate::{ecosystems::{BareRange, DependencyScope, EcosystemExt}, error::Error, install::{InstallContext, ResolutionResult}, manifest::helpers::{parse_manifest_from_bytes, read_manifest}, project::Project, report::{with_report_result, StreamReport, StreamReportConfig}, resolvers};

#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub struct ResolveOptions {
    pub active_workspace_ident: Ident,

    /// What the dependencies are for; it tells which packages the names and
    /// the ranges without a protocol are about
    pub scope: DependencyScope,

    pub range_kind: RangeKind,
    pub resolve_tags: bool,
    pub allow_reuse: bool,
}

#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub struct LooseResolution {
    pub descriptor: Descriptor,
    pub locator: Option<Locator>,
}

/**
 * What `yarn up` is asked to do with a dependency the project declares.
 */
#[derive(Clone, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum UpgradeRequest {
    /// Only the name of the package was given: go to its latest release
    Latest,

    /// Same for a crate, with other features than the ones it's declared with
    LatestCrate(CargoRangeParameters),

    /// A range was given along with the name
    Range(Range),
}

fn format_loose_crate(ident: &Ident, selector: &Option<String>, parameters: &Option<String>) -> String {
    let mut formatted
        = format!("cargo:{}", ident.to_file_string());

    if let Some(selector) = selector {
        formatted.push_str(&format!("@{selector}"));
    }

    if let Some(parameters) = parameters {
        formatted.push_str(&format!("#{parameters}"));
    }

    formatted
}

#[zpm_enum(or_else = |s| Err(Error::InvalidRange(s.to_string())))]
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
#[derive_variants(Clone, Debug, PartialEq, Eq, Hash)]
pub enum LooseDescriptor {
    #[pattern(r"jsr:(?<ident>(?:@[^/]*/)?[^@/]+)(?:@(?<selector>.*))?")]
    #[to_file_string(|params| match &params.selector {
        Some(selector) => format!("jsr:{}@{}", params.ident.to_file_string(), selector),
        None => format!("jsr:{}", params.ident.to_file_string()),
    })]
    #[to_print_string(|params| DataType::Ident.colorize(&match &params.selector {
        Some(selector) => format!("jsr:{}@{}", params.ident.to_file_string(), selector),
        None => format!("jsr:{}", params.ident.to_file_string()),
    }))]
    Jsr {
        ident: Ident,
        selector: Option<String>,
    },

    #[pattern(r"cargo:(?<ident>[^@#]+)(?:@(?<selector>[^#]*))?(?:#(?<parameters>.*))?")]
    #[to_file_string(|params| format_loose_crate(&params.ident, &params.selector, &params.parameters))]
    #[to_print_string(|params| DataType::Ident.colorize(&format_loose_crate(&params.ident, &params.selector, &params.parameters)))]
    Cargo {
        ident: Ident,
        selector: Option<String>,
        parameters: Option<String>,
    },

    #[pattern(r"(?<descriptor>.*)")]
    #[to_file_string(|params| params.descriptor.to_file_string())]
    #[to_print_string(|params| params.descriptor.to_print_string())]
    Descriptor {
        descriptor: Descriptor,
    },

    #[pattern(r"(?<ident>.*)")]
    #[to_file_string(|params| params.ident.to_file_string())]
    #[to_print_string(|params| params.ident.to_print_string())]
    Ident {
        ident: Ident,
    },

    #[pattern(r"(?<range>.*)")]
    #[to_file_string(|params| params.range.to_file_string())]
    #[to_print_string(|params| params.range.to_print_string())]
    Range {
        range: Range,
    },
}

impl LooseDescriptor {
    /// Whether the descriptor explicitly asks for a crate.
    pub fn is_crate(&self) -> bool {
        match self {
            LooseDescriptor::Cargo(_) => true,
            LooseDescriptor::Descriptor(params) => matches!(params.descriptor.range, Range::Cargo(_)) || self.renamed_crate().is_some(),
            LooseDescriptor::Range(params) => matches!(params.range, Range::Cargo(_)),
            _ => false,
        }
    }

    /// The names of the packages a descriptor of the command line is about,
    /// as a pattern, along with the ecosystem it restricts them to (as for
    /// `cargo:serde`) and how the messages name it. None for those that only
    /// tell which package they're about once resolved.
    pub fn name_pattern(&self) -> Option<(&Ident, Option<EcosystemName>, String)> {
        match self {
            LooseDescriptor::Ident(params) => Some((&params.ident, None, params.ident.to_file_string())),
            LooseDescriptor::Descriptor(params) => Some((&params.descriptor.ident, None, params.descriptor.ident.to_file_string())),
            LooseDescriptor::Cargo(params) => Some((&params.ident, Some(EcosystemName::Cargo), format_loose_crate(&params.ident, &None, &None))),
            LooseDescriptor::Jsr(_) | LooseDescriptor::Range(_) => None,
        }
    }

    /// The crate a dependency renames without giving it a requirement
    /// (`json@cargo:serde_json`), which isn't enough to make a range.
    pub fn renamed_crate(&self) -> Option<Ident> {
        let LooseDescriptor::Descriptor(params) = self else {
            return None;
        };

        let Range::AnonymousTag(params) = &params.descriptor.range else {
            return None;
        };

        params.tag.strip_prefix("cargo:")
            .and_then(|name| Ident::from_file_string(name).ok())
    }

    // Glob expansion doesn't work amazingly well with scoped packages since
    // they stop at slashes. To avoid that we just replace all slashes with
    // an arbitrary symbol that doesn't appear in valid identifiers.
    pub fn expand_ident(ident: &Ident, all_idents: &BTreeSet<Ident>) -> Vec<Ident> {
        let noslash_glob = ident.as_str()
            .replace("/", "&");

        let glob
            = Glob::new(&noslash_glob).unwrap();

        let mut idents = Vec::new();

        for ident in all_idents.iter() {
            let noslash_ident = ident.as_str()
                .replace("/", "&");

            if glob.is_match(noslash_ident.as_str()) {
                idents.push(ident.clone());
            }
        }

        idents
    }

    pub async fn resolve_all<'a>(context: &'a InstallContext<'a>, options: &'a ResolveOptions, loose_descriptors: &[LooseDescriptor]) -> Result<Vec<LooseResolution>, Error> {
        let mut futures: Vec<BoxFuture<'a, Result<LooseResolution, Error>>> = vec![];

        for loose_descriptor in loose_descriptors {
            let loose_descriptor
                = loose_descriptor.clone();

            let future
                = async move { loose_descriptor.resolve(context, &options).await };

            futures.push(future.boxed());
        }

        LooseDescriptor::join_all(futures).await
    }

    pub async fn resolve_all_upgrades<'a>(context: &'a InstallContext<'a>, options: &'a ResolveOptions, upgrades: &[(DependencyScope, Descriptor, UpgradeRequest)]) -> Result<Vec<LooseResolution>, Error> {
        let mut futures: Vec<BoxFuture<'a, Result<LooseResolution, Error>>> = vec![];

        for (scope, declared, request) in upgrades {
            let options = ResolveOptions {
                scope: scope.clone(),
                ..options.clone()
            };

            let declared
                = declared.clone();
            let request
                = request.clone();

            let future
                = async move { LooseDescriptor::resolve_upgrade(context, &options, &declared, &request).await };

            futures.push(future.boxed());
        }

        LooseDescriptor::join_all(futures).await
    }

    async fn join_all<'a>(futures: Vec<BoxFuture<'a, Result<LooseResolution, Error>>>) -> Result<Vec<LooseResolution>, Error> {
        let report = StreamReport::new(StreamReportConfig {
            ..StreamReportConfig::default()
        });

        let descriptors = with_report_result(report, async {
            futures::future::join_all(futures).await
                .into_iter()
                .collect::<Result<Vec<_>, Error>>()
        }).await?;

        Ok(descriptors)
    }

    pub async fn resolve(&self, context: &InstallContext<'_>, options: &ResolveOptions) -> Result<LooseResolution, Error> {
        match self {
            LooseDescriptor::Range(RangeLooseDescriptor {range: Range::Tarball(params)}) => {
                let params_path
                    = params.path.clone();

                let ident = tokio::task::spawn_blocking(move || -> Result<Ident, Error> {
                    let path
                        = Path::try_from(&params_path)?;

                    let tgz_content = path
                        .fs_read_prealloc()?;

                    let tar_content
                        = tar::unpack_tgz(&tgz_content)?;

                    let package_json_entry
                        = tar_iter::TarIterator::new(&tar_content)
                            .filter_map(|entry| entry.ok())
                            .strip_first_segment()
                            .find(|entry| entry.name.basename() == Some("package.json"));

                    let Some(package_json_entry) = package_json_entry else {
                        return Err(Error::ManifestNotFound(path.with_join_str("package.json")));
                    };

                    let manifest
                        = parse_manifest_from_bytes(&package_json_entry.data)?;

                    let ident = manifest.name
                        .ok_or_else(|| Error::MissingPackageName)?;

                    Ok(ident)
                }).await??;

                let descriptor
                    = Descriptor::new(ident, TarballRange {path: params.path.clone()}.into());

                Ok(LooseResolution {
                    descriptor,
                    locator: None,
                })
            }

            LooseDescriptor::Range(RangeLooseDescriptor {range: Range::Folder(params)}) => {
                let path
                    = Path::try_from(&params.path)?;

                let manifest_path = path
                    .with_join_str("package.json");
                let manifest
                    = read_manifest(&manifest_path)?;

                let ident = manifest.name
                    .ok_or_else(|| Error::MissingPackageName)?;

                let descriptor
                    = Descriptor::new(ident, FolderRange {path: params.path.clone()}.into());

                Ok(LooseResolution {
                    descriptor,
                    locator: None,
                })
            },

            LooseDescriptor::Range(RangeLooseDescriptor {range}) => {
                Err(Error::UnsufficientLooseDescriptor(range.clone()))
            },

            // What a crate is added with depends on the manifest it's added
            // to; it isn't a package otherwise
            LooseDescriptor::Cargo(_) => {
                Err(Error::UnsupportedCrateDescriptor(self.clone()))
            },

            LooseDescriptor::Jsr(JsrLooseDescriptor {ident, selector}) => {
                match selector {
                    Some(selector) => {
                        if let Ok(range) = zpm_semver::Range::from_file_string(selector) {
                            LooseDescriptor::resolve_jsr_semver(context, ident, None, &range).await
                        } else {
                            LooseDescriptor::resolve_jsr_tag(context, options, ident, None, selector).await
                        }
                    },

                    None => {
                        LooseDescriptor::resolve_jsr_tag(context, options, ident, None, "latest").await
                    },
                }
            },

            // Builtin packages aren't published on the registry: asked for
            // without a protocol, they get their own.
            LooseDescriptor::Descriptor(DescriptorLooseDescriptor {descriptor: Descriptor {ident, range: Range::AnonymousSemver(AnonymousSemverRange {range}), ..}}) if resolvers::builtin::is_builtin_package(ident) => {
                Ok(LooseResolution {
                    descriptor: Descriptor::new(ident.clone(), BuiltinRange {range: range.clone()}.into()),
                    locator: None,
                })
            },

            LooseDescriptor::Descriptor(DescriptorLooseDescriptor {descriptor: Descriptor {ident, range: Range::AnonymousTag(AnonymousTagRange {tag}), ..}}) if tag.as_str() == "latest" && resolvers::builtin::is_builtin_package(ident) => {
                LooseDescriptor::resolve_builtin_latest(context, options, ident).await
            },

            // From there on, a range always names the registry it's about
            LooseDescriptor::Descriptor(DescriptorLooseDescriptor {descriptor: Descriptor {ident, range, ..}}) if BareRange::of(range).is_some() => {
                let ident
                    = options.scope.ecosystem.canonicalize_ident(ident);
                let range
                    = options.scope.ecosystem.qualify_range(&ident, range)?;

                let qualified_descriptor = LooseDescriptor::Descriptor(DescriptorLooseDescriptor {
                    descriptor: Descriptor::new(ident, range),
                });

                Box::pin(qualified_descriptor.resolve(context, options)).await
            },

            LooseDescriptor::Descriptor(DescriptorLooseDescriptor {descriptor: Descriptor {ident, range: Range::RegistrySemver(RegistrySemverRange {ident: ident_range, range}), ..}}) => {
                LooseDescriptor::resolve_registry_semver(context, ident, ident_range.as_ref(), range).await
            }

            LooseDescriptor::Descriptor(DescriptorLooseDescriptor {descriptor: Descriptor {ident, range: Range::RegistryTag(RegistryTagRange {ident: ident_range, tag}), ..}}) => {
                LooseDescriptor::resolve_registry_tag(context, options, ident, ident_range.as_ref(), tag.as_str()).await
            },

            LooseDescriptor::Descriptor(DescriptorLooseDescriptor {descriptor: Descriptor {ident, range: Range::JsrSemver(JsrSemverRange {ident: ident_range, range}), ..}}) => {
                LooseDescriptor::resolve_jsr_semver(context, ident, ident_range.as_ref(), range).await
            },

            LooseDescriptor::Descriptor(DescriptorLooseDescriptor {descriptor: Descriptor {ident, range: Range::JsrTag(JsrTagRange {ident: ident_range, tag}), ..}}) => {
                LooseDescriptor::resolve_jsr_tag(context, options, ident, ident_range.as_ref(), tag.as_str()).await
            },

            LooseDescriptor::Descriptor(DescriptorLooseDescriptor {descriptor: Descriptor {ident, range: Range::PypiTag(PypiTagRange {ident: range_ident, tag, parameters}), ..}}) => {
                LooseDescriptor::resolve_pypi_tag(context, options, ident, range_ident.as_ref(), tag.as_str(), parameters.as_ref()).await
            },

            LooseDescriptor::Descriptor(DescriptorLooseDescriptor {descriptor}) => {
                Ok(LooseResolution {
                    descriptor: descriptor.clone(),
                    locator: None,
                })
            },

            LooseDescriptor::Ident(IdentLooseDescriptor {ident}) => {
                let project = context.project.as_ref()
                    .expect("Project is required for resolving loose identifiers");

                if ident != &options.active_workspace_ident && project.try_package_workspace_by_ident(ident).is_some() {
                    let descriptor
                        = Descriptor::new(ident.clone(), WorkspaceMagicRange {magic: options.range_kind}.into());

                    return Ok(LooseResolution {
                        descriptor,
                        locator: None,
                    });
                }

                if options.allow_reuse && project.config.settings.prefer_reuse.value {
                    if let Some(descriptor) = find_project_descriptor(project, options.scope.ecosystem, ident.clone())? {
                        return Ok(LooseResolution {
                            descriptor: descriptor.clone(),
                            locator: None,
                        });
                    }
                }

                if resolvers::builtin::is_builtin_package(ident) {
                    return LooseDescriptor::resolve_builtin_latest(context, options, ident).await;
                }

                let latest_descriptor = LooseDescriptor::Descriptor(DescriptorLooseDescriptor {
                    descriptor: Descriptor::new(ident.clone(), AnonymousTagRange {tag: "latest".into()}.into()),
                });

                Box::pin(latest_descriptor.resolve(context, options)).await
            },
        }
    }

    /**
     * Resolve what a dependency the project declares becomes once upgraded.
     * The declared descriptor is the one of the package itself (patches are
     * a concern of the caller: they wrap whatever we return).
     *
     * The name of a dependency isn't enough to tell where its releases are,
     * nor what the range the user typed means: `^2.0.0` is a version of an
     * npm package for most dependencies, but of another npm package for an
     * alias, of a JSR package for a `jsr:` range, and of Node.js for
     * `@yarnpkg/node`. The upgrade is thus resolved from the range the
     * dependency is declared with:
     *
     * - References to a catalog stay as they are; the range they stand for
     *   is declared by the catalog, and upgraded there. Only another catalog
     *   reference replaces them.
     *
     * - Ranges that select versions of a package published somewhere (npm
     *   ranges and tags, with or without an alias; `jsr:` ranges and tags;
     *   `builtin:` ranges) go to the latest release of that same package
     *   when no range is requested, and take the requested versions of that
     *   same package when the request is a bare semver range or tag.
     *
     * - `pypi:` ranges do the same as well, going by the syntax of the Python
     *   packages (`>=1.2`, not `^1.2`), and keep their extras and markers.
     *
     * - `cargo:` ranges do the same with the crate they're about, going by
     *   the meaning Cargo gives to the requested range. The features aren't
     *   part of the result: the manifest keeps those it has.
     *
     * - Everything else (`workspace:`, git repositories, urls, files,
     *   folders, `link:`, `portal:`, `exec:`) has no latest release to go to
     *   and keeps its range when none is requested; the install
     *   will resolve it again. A bare semver range still selects versions
     *   of the workspace for the `workspace:` ranges that accept one.
     *
     * - In every other case the requested range replaces the declared one:
     *   either it names its own protocol, which says where the package must
     *   come from, or the declared range has no versions to select from.
     *
     * A dependency declared without a protocol is one of the ecosystem of
     * the manifest declaring it, as set by the scope of the options.
     */
    pub async fn resolve_upgrade(context: &InstallContext<'_>, options: &ResolveOptions, declared: &Descriptor, request: &UpgradeRequest) -> Result<LooseResolution, Error> {
        let ident
            = &declared.ident;

        let qualified_range
            = options.scope.ecosystem.qualify_range(ident, &declared.range)?;

        let keep = || Ok(LooseResolution {
            descriptor: declared.clone(),
            locator: None,
        });

        match (&qualified_range, request) {
            (Range::Catalog(_), UpgradeRequest::Latest) => {
                keep()
            },

            (Range::Catalog(_), UpgradeRequest::Range(range)) if !matches!(range, Range::Catalog(_)) => {
                keep()
            },

            (
                Range::RegistrySemver(RegistrySemverRange {ident: None, ..}) |
                Range::RegistryTag(RegistryTagRange {ident: None, ..}),
                UpgradeRequest::Latest,
            ) if options.scope.ecosystem == EcosystemName::Npm => {
                LooseDescriptor::Ident(IdentLooseDescriptor {ident: ident.clone()}).resolve(context, options).await
            },

            (
                Range::RegistrySemver(RegistrySemverRange {ident: target, ..}) |
                Range::RegistryTag(RegistryTagRange {ident: target, ..}),
                UpgradeRequest::Latest,
            ) => {
                LooseDescriptor::resolve_registry_tag(context, options, ident, target.as_ref(), "latest").await
            },

            (
                Range::RegistrySemver(RegistrySemverRange {ident: target @ Some(_), ..}) |
                Range::RegistryTag(RegistryTagRange {ident: target @ Some(_), ..}),
                UpgradeRequest::Range(Range::AnonymousSemver(AnonymousSemverRange {range})),
            ) => {
                LooseDescriptor::resolve_registry_semver(context, ident, target.as_ref(), range).await
            },

            (
                Range::RegistrySemver(RegistrySemverRange {ident: target @ Some(_), ..}) |
                Range::RegistryTag(RegistryTagRange {ident: target @ Some(_), ..}),
                UpgradeRequest::Range(Range::AnonymousTag(AnonymousTagRange {tag})),
            ) => {
                LooseDescriptor::resolve_registry_tag(context, options, ident, target.as_ref(), tag.as_str()).await
            },

            (
                Range::JsrSemver(JsrSemverRange {ident: target, ..}) |
                Range::JsrTag(JsrTagRange {ident: target, ..}),
                UpgradeRequest::Latest,
            ) => {
                LooseDescriptor::resolve_jsr_tag(context, options, ident, target.as_ref(), "latest").await
            },

            (
                Range::JsrSemver(JsrSemverRange {ident: target, ..}) |
                Range::JsrTag(JsrTagRange {ident: target, ..}),
                UpgradeRequest::Range(Range::AnonymousSemver(AnonymousSemverRange {range})),
            ) => {
                LooseDescriptor::resolve_jsr_semver(context, ident, target.as_ref(), range).await
            },

            (
                Range::JsrSemver(JsrSemverRange {ident: target, ..}) |
                Range::JsrTag(JsrTagRange {ident: target, ..}),
                UpgradeRequest::Range(Range::AnonymousTag(AnonymousTagRange {tag})),
            ) => {
                LooseDescriptor::resolve_jsr_tag(context, options, ident, target.as_ref(), tag.as_str()).await
            },

            // A package of npm stays one in the manifests of other ecosystems
            (
                Range::RegistrySemver(RegistrySemverRange {ident: None, ..}) |
                Range::RegistryTag(RegistryTagRange {ident: None, ..}),
                UpgradeRequest::Range(range),
            ) if BareRange::of(range).is_some() && options.scope.ecosystem != EcosystemName::Npm => {
                let options = ResolveOptions {
                    scope: DependencyScope::default(),
                    ..options.clone()
                };

                LooseDescriptor::Descriptor(DescriptorLooseDescriptor {
                    descriptor: Descriptor::new(ident.clone(), range.clone()),
                }).resolve(context, &options).await
            },

            // The variants of a release are pinned to it
            (
                Range::PypiSpecifier(PypiSpecifierRange {parameters: Some(parameters), ..}),
                UpgradeRequest::Latest,
            ) if parameters.platform.is_some() => {
                keep()
            },

            (
                Range::PypiSpecifier(PypiSpecifierRange {ident: target, parameters, ..}) |
                Range::PypiTag(PypiTagRange {ident: target, parameters, ..}),
                UpgradeRequest::Latest,
            ) => {
                LooseDescriptor::resolve_pypi_tag(context, options, ident, target.as_ref(), "latest", parameters.as_ref()).await
            },

            // Read again from what was typed: the versions and the operators
            // aren't those of npm
            (
                Range::PypiSpecifier(PypiSpecifierRange {ident: target, parameters, ..}) |
                Range::PypiTag(PypiTagRange {ident: target, parameters, ..}),
                UpgradeRequest::Range(range),
            ) if BareRange::of(range).is_some() => {
                match EcosystemName::Pypi.qualify_range(ident, range)? {
                    Range::PypiSpecifier(params) => Ok(LooseResolution {
                        descriptor: Descriptor::new(ident.clone(), PypiSpecifierRange {ident: target.clone(), specifier: params.specifier, parameters: parameters.clone()}.into()),
                        locator: None,
                    }),

                    _ => LooseDescriptor::resolve_pypi_tag(context, options, ident, target.as_ref(), "latest", parameters.as_ref()).await,
                }
            },

            // The ranges of the repositories stay the same, whatever they
            // currently lead to
            (Range::Cargo(CargoRange {source: Some(_), ..}), UpgradeRequest::Latest | UpgradeRequest::LatestCrate(_)) => {
                keep()
            },

            (Range::Cargo(CargoRange {ident: target, ..}), request) => {
                let unsupported = |reason: String| Error::UnsupportedCrateUpgrade(ident.clone(), reason);

                let range = match request {
                    // Asked for with its protocol, which replaces everything
                    UpgradeRequest::Range(range @ Range::Cargo(_)) => {
                        range.clone()
                    },

                    // Read again from what was typed: `1.2` doesn't have the
                    // same meaning for Cargo as it has for npm
                    UpgradeRequest::Range(Range::AnonymousSemver(params)) => {
                        let requirement = CargoRequirement::from_file_string(params.range.source.as_str())
                            .map_err(|err| unsupported(err.to_string()))?;

                        CargoRange {ident: target.clone(), requirement, source: None, parameters: None}.into()
                    },

                    UpgradeRequest::Range(Range::AnonymousTag(params)) if params.tag.as_str() != "latest" => {
                        return Err(unsupported("the crates don't have tags".to_string()));
                    },

                    UpgradeRequest::Latest | UpgradeRequest::LatestCrate(_) | UpgradeRequest::Range(Range::AnonymousTag(_)) => {
                        if !options.resolve_tags {
                            return Err(unsupported("the crates don't have tags to keep".to_string()));
                        }

                        let requirement
                            = resolvers::cargo::resolve_latest(context, &options.scope, target.as_ref().unwrap_or(ident), options.range_kind).await?;

                        let parameters = match request {
                            UpgradeRequest::LatestCrate(parameters) => Some(parameters.clone()),
                            _ => None,
                        };

                        CargoRange {ident: target.clone(), requirement, source: None, parameters}.into()
                    },

                    UpgradeRequest::Range(range) => {
                        return Err(unsupported(format!("{} isn't the range of a crate", range.to_print_string())));
                    },
                };

                Ok(LooseResolution {
                    descriptor: Descriptor::new(ident.clone(), range),
                    locator: None,
                })
            },

            (Range::Builtin(_), UpgradeRequest::Latest) => {
                LooseDescriptor::resolve_builtin_latest(context, options, ident).await
            },

            (Range::Builtin(_), UpgradeRequest::Range(Range::AnonymousSemver(AnonymousSemverRange {range}))) => {
                Ok(LooseResolution {
                    descriptor: Descriptor::new(ident.clone(), BuiltinRange {range: range.clone()}.into()),
                    locator: None,
                })
            },

            (
                Range::WorkspaceMagic(_) |
                Range::WorkspaceSemver(_),
                UpgradeRequest::Range(Range::AnonymousSemver(AnonymousSemverRange {range})),
            ) => {
                Ok(LooseResolution {
                    descriptor: Descriptor::new(ident.clone(), WorkspaceSemverRange {range: range.clone()}.into()),
                    locator: None,
                })
            },

            (_, UpgradeRequest::Latest | UpgradeRequest::LatestCrate(_)) => {
                keep()
            },

            (_, UpgradeRequest::Range(range)) => {
                let descriptor
                    = Descriptor::new(ident.clone(), range.clone());

                LooseDescriptor::Descriptor(DescriptorLooseDescriptor {descriptor}).resolve(context, options).await
            },
        }
    }

    /**
     * Resolve the newest version that the range a dependency is declared
     * with accepts, as the range to declare for it: a range with the
     * modifier of the options (`^1.2.0` becomes `^1.5.3` when `1.5.3` is
     * the newest `1.x` release) that keeps the protocol and the alias of
     * the declared range. A range that's a version (`1.2.0`) accepts the
     * versions its caret range accepts, which are the releases it would get
     * if it allowed any. As for `resolve_upgrade`, the declared descriptor
     * is the one of the package itself, patches set aside.
     *
     * The resolvers of the install are the ones that select the version,
     * so the settings that restrict what a range can resolve to
     * (`npmMinimalAgeGate`, `npmPreapprovedPackages`, ...) apply here too.
     *
     * Ranges that don't select among versions (tags, `workspace:`, git
     * repositories, paths, ...) resolve to `None`.
     */
    pub async fn resolve_newest_in_range(context: &InstallContext<'_>, options: &ResolveOptions, declared: &Descriptor) -> Result<Option<LooseResolution>, Error> {
        let ident
            = &declared.ident;

        let widen = |range: &zpm_semver::Range| match zpm_semver::Version::from_file_string(range.source.as_str()) {
            Ok(version) => zpm_semver::Range::caret(version),
            Err(_) => range.clone(),
        };

        let resolution = match &declared.range {
            Range::Builtin(BuiltinRange {range}) => {
                LooseDescriptor::resolve_builtin_newest(context, options, ident, &widen(range)).await?
            },

            Range::AnonymousSemver(AnonymousSemverRange {range}) if resolvers::builtin::is_builtin_package(ident) => {
                LooseDescriptor::resolve_builtin_newest(context, options, ident, &widen(range)).await?
            },

            Range::AnonymousSemver(AnonymousSemverRange {range}) | Range::RegistrySemver(RegistrySemverRange {range, ident: None}) => {
                LooseDescriptor::resolve_registry_newest(context, options, ident, None, &widen(range)).await?
            },

            Range::RegistrySemver(RegistrySemverRange {range, ident: range_ident @ Some(_)}) => {
                LooseDescriptor::resolve_registry_newest(context, options, ident, range_ident.as_ref(), &widen(range)).await?
            },

            Range::JsrSemver(JsrSemverRange {range, ident: range_ident}) => {
                let descriptor
                    = Descriptor::new(ident.clone(), JsrSemverRange {ident: range_ident.clone(), range: widen(range)}.into());

                let Range::JsrSemver(range_params) = &descriptor.range else {
                    panic!("Invalid range");
                };

                let resolution_result
                    = resolvers::jsr::resolve_semver_descriptor(context, &descriptor, range_params).await?;

                LooseDescriptor::pin_jsr_version(context, options, ident, range_ident.as_ref(), resolution_result).await?
            },

            _ => {
                return Ok(None);
            },
        };

        Ok(Some(resolution))
    }

    async fn resolve_registry_newest(context: &InstallContext<'_>, options: &ResolveOptions, ident: &Ident, range_ident: Option<&Ident>, range: &zpm_semver::Range) -> Result<LooseResolution, Error> {
        let descriptor
            = Descriptor::new(ident.clone(), RegistrySemverRange {ident: range_ident.cloned(), range: range.clone()}.into());

        let Range::RegistrySemver(range_params) = &descriptor.range else {
            panic!("Invalid range");
        };

        let resolution_result
            = resolvers::npm::resolve_semver_descriptor(context, &descriptor, range_params).await?;

        LooseDescriptor::pin_registry_version(context, options, ident, range_ident, resolution_result).await
    }

    async fn resolve_builtin_newest(context: &InstallContext<'_>, options: &ResolveOptions, ident: &Ident, range: &zpm_semver::Range) -> Result<LooseResolution, Error> {
        let descriptor
            = Descriptor::new(ident.clone(), BuiltinRange {range: range.clone()}.into());

        let Range::Builtin(range_params) = &descriptor.range else {
            panic!("Invalid range");
        };

        let resolution_result
            = resolvers::builtin::resolve_builtin_descriptor(context, &descriptor, range_params).await?;

        let range = resolution_result.resolution.version
            .to_range(options.range_kind);

        Ok(LooseResolution {
            descriptor: Descriptor::new(ident.clone(), BuiltinRange {range}.into()),
            locator: Some(resolution_result.resolution.locator),
        })
    }

    async fn resolve_builtin_latest(context: &InstallContext<'_>, options: &ResolveOptions, ident: &Ident) -> Result<LooseResolution, Error> {
        let any_descriptor
            = Descriptor::new(ident.clone(), BuiltinRange {range: zpm_semver::Range::any()}.into());

        let Range::Builtin(range_params) = &any_descriptor.range else {
            panic!("Invalid range");
        };

        let resolution_result
            = resolvers::builtin::resolve_builtin_descriptor(context, &any_descriptor, range_params).await?;

        let range = resolution_result.resolution.version
            .to_range(options.range_kind);

        let descriptor
            = Descriptor::new(ident.clone(), BuiltinRange {range}.into());

        Ok(LooseResolution {
            descriptor,
            locator: Some(resolution_result.resolution.locator),
        })
    }

    async fn resolve_registry_semver(context: &InstallContext<'_>, ident: &Ident, range_ident: Option<&Ident>, range: &zpm_semver::Range) -> Result<LooseResolution, Error> {
        let descriptor
            = Descriptor::new(ident.clone(), RegistrySemverRange {ident: range_ident.cloned(), range: range.clone()}.into());

        let Range::RegistrySemver(range_params) = &descriptor.range else {
            panic!("Invalid range");
        };

        // Explicit semver ranges are kept exactly as the user wrote them; the
        // range modifier flags only apply to the ranges we generate when
        // resolving tags. Ranges starting with a version (`1.2.3`, `^1.2.3`,
        // `~1.2`, ...) are still resolved upfront to pin the version the
        // install will use; the others are left to the install.
        if range_params.range.kind().is_none() {
            return Ok(LooseResolution {
                descriptor,
                locator: None,
            });
        }

        let resolution_result
            = resolvers::npm::resolve_semver_descriptor(context, &descriptor, &range_params).await?;

        Ok(LooseResolution {
            descriptor,
            locator: Some(resolution_result.resolution.locator),
        })
    }

    async fn resolve_registry_tag(context: &InstallContext<'_>, options: &ResolveOptions, ident: &Ident, range_ident: Option<&Ident>, tag: &str) -> Result<LooseResolution, Error> {
        if !options.resolve_tags {
            let descriptor
                = Descriptor::new(ident.clone(), RegistryTagRange {ident: range_ident.cloned(), tag: tag.into()}.into());

            return Ok(LooseResolution {
                descriptor,
                locator: None,
            });
        }

        let descriptor
            = Descriptor::new(ident.clone(), RegistryTagRange {ident: range_ident.cloned(), tag: tag.into()}.into());

        let Range::RegistryTag(range_params) = &descriptor.range else {
            panic!("Invalid range");
        };

        let resolution_result
            = resolvers::npm::resolve_tag_descriptor(context, &descriptor, &range_params).await?;

        LooseDescriptor::pin_registry_version(context, options, ident, range_ident, resolution_result).await
    }

    /**
     * Turn the version a registry range or tag resolved to into the range
     * to declare for it, with the modifier of the options.
     */
    async fn pin_registry_version(context: &InstallContext<'_>, options: &ResolveOptions, ident: &Ident, range_ident: Option<&Ident>, resolution_result: ResolutionResult) -> Result<LooseResolution, Error> {
        let range = resolution_result.resolution.version
            .to_range(options.range_kind);

        let descriptor
            = Descriptor::new(ident.clone(), RegistrySemverRange {ident: range_ident.cloned(), range: range.clone()}.into());

        let Range::RegistrySemver(range_params) = &descriptor.range else {
            panic!("Invalid range");
        };

        // We must check whether resolving the range would yield a
        // different version than the one we just resolved (this can
        // happen if, say, we have `rc: 1.0.0-rc.1`, and there's a
        // release version `1.1.0`).
        //
        // In that case we force the descriptor to use a fixed version
        // rather than the requested range_kind.

        let resolution_check_result
            = resolvers::npm::resolve_semver_descriptor(context, &descriptor, &range_params).await?;

        if resolution_check_result.resolution.version == resolution_result.resolution.version {
            let descriptor
                = Descriptor::new(ident.clone(), RegistrySemverRange {ident: range_ident.cloned(), range: range.clone()}.into());

            Ok(LooseResolution {
                descriptor,
                locator: Some(resolution_check_result.resolution.locator),
            })
        } else {
            let fixed_range = resolution_result.resolution.version
                .to_range(RangeKind::Exact);

            let descriptor
                = Descriptor::new(ident.clone(), RegistrySemverRange {ident: range_ident.cloned(), range: fixed_range.clone()}.into());

            Ok(LooseResolution {
                descriptor,
                locator: Some(resolution_result.resolution.locator),
            })
        }
    }

    async fn resolve_pypi_tag(context: &InstallContext<'_>, options: &ResolveOptions, ident: &Ident, range_ident: Option<&Ident>, tag: &str, parameters: Option<&PypiRangeParameters>) -> Result<LooseResolution, Error> {
        // PyPI doesn't have any other tag; the install refuses them
        let range = match options.resolve_tags && tag == "latest" {
            true => PypiSpecifierRange {
                ident: range_ident.cloned(),
                specifier: resolvers::pypi::resolve_latest(context, &options.scope, range_ident.unwrap_or(ident), options.range_kind).await?,
                parameters: parameters.cloned(),
            }.into(),

            false => PypiTagRange {
                ident: range_ident.cloned(),
                tag: tag.into(),
                parameters: parameters.cloned(),
            }.into(),
        };

        // The version is left to the solver, which has to agree on it with
        // everything else the environment contains
        Ok(LooseResolution {
            descriptor: Descriptor::new(ident.clone(), range),
            locator: None,
        })
    }

    async fn resolve_jsr_semver(context: &InstallContext<'_>, ident: &Ident, range_ident: Option<&Ident>, range: &zpm_semver::Range) -> Result<LooseResolution, Error> {
        let descriptor
            = Descriptor::new(ident.clone(), JsrSemverRange {ident: range_ident.cloned(), range: range.clone()}.into());

        let Range::JsrSemver(range_params) = &descriptor.range else {
            panic!("Invalid range");
        };

        // Same as for the npm registry: explicit ranges are kept as-is
        if range_params.range.kind().is_none() {
            return Ok(LooseResolution {
                descriptor,
                locator: None,
            });
        }

        let resolution_result
            = resolvers::jsr::resolve_semver_descriptor(context, &descriptor, &range_params).await?;

        Ok(LooseResolution {
            descriptor,
            locator: Some(resolution_result.resolution.locator),
        })
    }

    async fn resolve_jsr_tag(context: &InstallContext<'_>, options: &ResolveOptions, ident: &Ident, range_ident: Option<&Ident>, tag: &str) -> Result<LooseResolution, Error> {
        if !options.resolve_tags {
            let descriptor
                = Descriptor::new(ident.clone(), JsrTagRange {ident: range_ident.cloned(), tag: tag.into()}.into());

            return Ok(LooseResolution {
                descriptor,
                locator: None,
            });
        }

        let descriptor
            = Descriptor::new(ident.clone(), JsrTagRange {ident: range_ident.cloned(), tag: tag.into()}.into());

        let Range::JsrTag(range_params) = &descriptor.range else {
            panic!("Invalid range");
        };

        let resolution_result
            = resolvers::jsr::resolve_tag_descriptor(context, &descriptor, &range_params).await?;

        LooseDescriptor::pin_jsr_version(context, options, ident, range_ident, resolution_result).await
    }

    /**
     * Same as `pin_registry_version`, for the packages published on JSR.
     */
    async fn pin_jsr_version(context: &InstallContext<'_>, options: &ResolveOptions, ident: &Ident, range_ident: Option<&Ident>, resolution_result: ResolutionResult) -> Result<LooseResolution, Error> {
        let range = resolution_result.resolution.version
            .to_range(options.range_kind);

        let descriptor
            = Descriptor::new(ident.clone(), JsrSemverRange {ident: range_ident.cloned(), range: range.clone()}.into());

        let Range::JsrSemver(range_params) = &descriptor.range else {
            panic!("Invalid range");
        };

        let resolution_check_result
            = resolvers::jsr::resolve_semver_descriptor(context, &descriptor, &range_params).await?;

        if resolution_check_result.resolution.version == resolution_result.resolution.version {
            Ok(LooseResolution {
                descriptor,
                locator: Some(resolution_check_result.resolution.locator),
            })
        } else {
            let fixed_range = resolution_result.resolution.version
                .to_range(RangeKind::Exact);

            let descriptor
                = Descriptor::new(ident.clone(), JsrSemverRange {ident: range_ident.cloned(), range: fixed_range.clone()}.into());

            Ok(LooseResolution {
                descriptor,
                locator: Some(resolution_result.resolution.locator),
            })
        }
    }
}

impl Default for LooseDescriptor {
    fn default() -> Self {
        LooseDescriptor::Ident(IdentLooseDescriptor {
            ident: Ident::new("")
        })
    }
}


/// The range the workspaces of an ecosystem use the most for a package.
fn find_project_descriptor(project: &Project, ecosystem: EcosystemName, ident: Ident) -> Result<Option<Descriptor>, Error> {
    let mut occurrences
        = BTreeMap::new();

    fn try_match<'a>(descriptor: &'a Descriptor, occurrences: &mut BTreeMap<&'a Descriptor, usize>) {
        occurrences.entry(descriptor)
            .and_modify(|count| *count += 1)
            .or_insert(1);
    }

    for workspace in project.workspaces.iter() {
        if workspace.ecosystem != ecosystem {
            continue;
        }

        if let Some(regular_descriptor) = workspace.package_json().and_then(|manifest| manifest.remote.dependencies.get(&ident)) {
            try_match(regular_descriptor, &mut occurrences);
        }

        if let Some(dev_descriptor) = workspace.package_json().and_then(|manifest| manifest.dev_dependencies.get(&ident)) {
            try_match(dev_descriptor, &mut occurrences);
        }
    }

    let best_match
        = occurrences.into_iter()
            .max_by_key(|(_, count)| *count)
            .map(|(descriptor, _)| descriptor.clone());

    Ok(best_match)
}
