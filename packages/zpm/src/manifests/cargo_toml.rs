//! What the commands do to the `Cargo.toml` files, which are the ones of
//! Cargo's linker.

use std::collections::{BTreeMap, BTreeSet};

use toml_edit::{Array, DocumentMut, InlineTable, Item, TableLike, Value};
use wax::{Glob, Program};
use zpm_git::{GitRange, GitSource, GitTreeish, PrepareParams};
use zpm_primitives::{CargoGitRange, CargoGitSelector, CargoGitSource, CargoRange, CargoRangeParameters, CargoRequirement, Descriptor, EcosystemName, Ident, LinkRange, Range, WorkspacePathRange};
use zpm_utils::{FromFileString, Path, ToFileString, ToHumanString};

use crate::{
    cargo::{
        git::repository,
        manifest::{CARGO_MANIFEST_NAME, CargoDependency, CargoDependencyKind, CargoDependencySource, CargoWorkspace},
        workspace::{IslandCrates, describe_island_crates},
    },
    declarations::{Declaration, DeclarationSource},
    descriptor_loose::{LooseDescriptor, LooseResolution, ResolveOptions},
    ecosystems::DependencyScope,
    error::Error,
    git,
    install::InstallContext,
    island::ResolvedIsland,
    manifests::{AddOptions, DeclaredDependency, DependencyKind, ManifestFormat, ManifestKind, WorkspaceDependencies},
    manifest_update::ManifestUpdate,
    project::{Project, Workspace},
    report::{StreamReport, StreamReportConfig, with_report_result},
    resolvers,
};

#[derive(Debug, Clone)]
pub struct CrateManifest {
    pub name: String,

    pub dependencies: Vec<DeclaredDependency>,
}

impl ManifestFormat for CrateManifest {
    const KIND: ManifestKind = ManifestKind::CargoToml;
    const FILE_NAME: &'static str = CARGO_MANIFEST_NAME;

    type Island = IslandCrates;

    fn describe_island(project: &Project, island_id: &str, workspaces: &[&Workspace]) -> Result<IslandCrates, Error> {
        describe_island_crates(&project.project_cwd, project.cargo_workspace(island_id)?.clone(), workspaces)
    }

    /// Cargo locks everything its crates may depend on, whatever is about to
    /// be built: all their dependencies, with all their features. The rules
    /// of the project are for the `package.json` files.
    fn island_dependencies(&self, _ctx: &InstallContext<'_>, _island: &ResolvedIsland, crates: &IslandCrates, workspace: &Workspace) -> Result<WorkspaceDependencies, Error> {
        let summary
            = &crates.summaries[&workspace.name];

        Ok(WorkspaceDependencies {
            declared: None,
            normalized: crates.dependencies[&workspace.name].clone(),
            requirements: Some((EcosystemName::Cargo, summary.requirements(&summary.all_features()))),
        })
    }

    fn dependencies(&self) -> Vec<DeclaredDependency> {
        self.dependencies.clone()
    }

    /// What the crates depend on is up to their island.
    fn foreign_dependencies(&self, _ctx: &InstallContext<'_>, _workspace: &Workspace) -> Result<BTreeMap<Ident, Descriptor>, Error> {
        Ok(BTreeMap::new())
    }

    async fn add_dependencies(&self, context: &InstallContext<'_>, workspace: &Workspace, descriptors: &[LooseDescriptor], options: &AddOptions, manifest_update: &mut ManifestUpdate) -> Result<Vec<LooseResolution>, Error> {
        let project = context.project
            .expect("The project is required to add dependencies");

        let manifest_path = workspace.path
            .with_join_str(CARGO_MANIFEST_NAME);

        let unsupported = |descriptor: &LooseDescriptor, reason: &str| {
            Error::UnsupportedManifestDependency(descriptor.to_print_string(), manifest_path.clone(), reason.to_string())
        };

        let siblings
            = Siblings::read(project, workspace)?;

        let mut document
            = read_document(&manifest_path)?;

        let report
            = StreamReport::new(StreamReportConfig::default());

        with_report_result(report, async {
            for descriptor in descriptors {
                if options.peer {
                    return Err(unsupported(descriptor, "crates don't have peer dependencies"));
                }

                if options.dev && options.optional {
                    return Err(unsupported(descriptor, "the development dependencies of a crate can't be optional"));
                }

                let request
                    = CrateRequest::parse(descriptor)
                        .map_err(|reason| unsupported(descriptor, &reason))?;

                let tables
                    = target_tables(&document, &request.name, options);

                let dependency
                    = resolve_request(context, &siblings, &document, &tables, request, &options.resolve_options).await?
                        .map_err(|reason| unsupported(descriptor, &reason))?;

                for table in &tables {
                    write_dependency(&mut document, table, &dependency, options.optional)
                        .ok_or_else(|| Error::InvalidCargoManifest(manifest_path.clone(), format!("`{}` must be a table", table.join("."))))?;
                }
            }

            Ok(())
        }).await?;

        manifest_update
            .write(&manifest_path, document.to_string().as_bytes())?;

        // Cargo's solver has the last word on the versions
        Ok(vec![])
    }

    /// The dependencies the crate inherits are declared by the root manifest
    /// of the project, once for all the crates inheriting them.
    fn declarations(&self, project: &Project, workspace: &Workspace) -> Result<Vec<Declaration>, Error> {
        let mut declarations
            = Vec::new();
        let mut inherited
            = Vec::new();

        let scope
            = project.dependency_scope(workspace);

        let manifest_path = workspace.path
            .with_join_str(CARGO_MANIFEST_NAME);

        let document
            = read_document(&manifest_path)?;

        for path in dependency_tables(&document) {
            for (name, item) in get_table(&document, &path).into_iter().flat_map(|table| table.iter()) {
                if item.get("workspace").is_some() {
                    inherited.push(name.to_string());
                } else {
                    declarations.extend(read_declaration(workspace, &scope, &manifest_path, &path, name, item));
                }
            }
        }

        if !inherited.is_empty() {
            let root_path = project.project_cwd
                .with_join_str(CARGO_MANIFEST_NAME);

            let document
                = read_document(&root_path)?;

            let shared_table
                = vec!["workspace".to_string(), "dependencies".to_string()];

            for name in &inherited {
                if let Some(item) = get_table(&document, &shared_table).and_then(|table| table.get(name)) {
                    declarations.extend(read_declaration(workspace, &scope, &root_path, &shared_table, name, item));
                }
            }
        }

        Ok(declarations)
    }

    fn write_ranges(&self, manifest_update: &mut ManifestUpdate, manifest_path: &Path, changes: &[&(&Declaration, Range)]) -> Result<(), Error> {
        let mut document
            = read_document(manifest_path)?;

        for (declaration, range) in changes {
            let Range::Cargo(CargoRange {ident, requirement, parameters}) = range else {
                return Err(Error::UnsupportedManifestDependency(
                    Descriptor::new(declaration.ident.clone(), range.clone()).to_print_string(),
                    manifest_path.clone(),
                    "only the crates of the registry can be upgraded in a Cargo.toml".to_string(),
                ));
            };

            let dependency = WrittenDependency {
                name: declaration.ident.to_file_string(),
                package: ident.as_ref().map(|ident| ident.to_file_string()),
                source: WrittenSource::Registry {requirement: format_requirement(requirement)},
                parameters: parameters.clone().unwrap_or_default(),
            };

            let segments
                = declaration.field_path.segments();

            write_dependency(&mut document, &segments[..segments.len() - 1], &dependency, false)
                .ok_or_else(|| Error::InvalidCargoManifest(manifest_path.clone(), format!("`{}` must be a table", segments[..segments.len() - 1].join("."))))?;
        }

        manifest_update
            .write(manifest_path, document.to_string().as_bytes())
    }

    fn remove_dependencies(&self, _project: &Project, workspace: &Workspace, patterns: &[&Glob<'_>], manifest_update: &mut ManifestUpdate) -> Result<(), Error> {
        let manifest_path = workspace.path
            .with_join_str(CARGO_MANIFEST_NAME);

        let mut document
            = read_document(&manifest_path)?;

        if remove_from_document(&mut document, |name| patterns.iter().any(|pattern| pattern.is_match(name))) {
            manifest_update
                .write(&manifest_path, document.to_string().as_bytes())?;
        }

        Ok(())
    }
}

/// A dependency of a crate of the project, as the other manifests declare
/// theirs: the crates of the project by their path, the other ones by their
/// requirement or by their repository. It's what the crate is described by,
/// which every command reads: what Yarn can't install is left for the
/// installs to report, when they get what the island solves the crates with.
/// The crates of other registries are thus left out, and the invalid features
/// are ignored.
pub fn declare_dependency(dependency: &CargoDependency, member_paths: &[Path]) -> Option<DeclaredDependency> {
    let range = match &dependency.source {
        CargoDependencySource::Path {path, ..} if member_paths.contains(path) => {
            Range::WorkspacePath(WorkspacePathRange {path: path.clone()})
        },

        CargoDependencySource::Path {path, ..} => {
            Range::Link(LinkRange {path: path.to_file_string()})
        },

        CargoDependencySource::Registry {registry: Some(_), ..} => {
            return None;
        },

        CargoDependencySource::Registry {requirement, registry: None} => Range::Cargo(CargoRange {
            ident: dependency.package.as_ref().map(Ident::new),
            requirement: requirement.clone(),
            parameters: CargoRangeParameters::new(&dependency.features, dependency.default_features).ok().flatten(),
        }),

        CargoDependencySource::Git {source, requirement} => Range::CargoGit(CargoGitRange {
            ident: dependency.package.as_ref().map(Ident::new),
            source: source.clone(),
            requirement: requirement.clone(),
            parameters: CargoRangeParameters::new(&dependency.features, dependency.default_features).ok().flatten(),
        }),
    };

    let kind = match dependency.kind {
        CargoDependencyKind::Dev => DependencyKind::Dev,
        CargoDependencyKind::Normal | CargoDependencyKind::Build if dependency.optional => DependencyKind::Optional,
        CargoDependencyKind::Normal | CargoDependencyKind::Build => DependencyKind::Regular,
    };

    Some(DeclaredDependency {
        kind,
        descriptor: Descriptor::new(Ident::new(&dependency.name), range),
    })
}


fn read_document(manifest_path: &Path) -> Result<DocumentMut, Error> {
    manifest_path.fs_read_text()?
        .parse::<DocumentMut>()
        .map_err(|err| Error::InvalidCargoManifest(manifest_path.clone(), err.to_string()))
}

/// A dependency on a crate of the registry, as declared by a table. The
/// other ones (by path, mostly) have no version to upgrade.
fn read_declaration(workspace: &Workspace, scope: &DependencyScope, manifest_path: &Path, table: &[String], name: &str, item: &Item) -> Option<Declaration> {
    let is_registry = ["path", "git", "registry"].iter()
        .all(|key| item.get(key).is_none_or(|value| *key == "registry" && value.as_str() == Some("crates-io")));

    if !is_registry {
        return None;
    }

    let version = item.as_str()
        .or_else(|| item.get("version")?.as_str())
        .unwrap_or_default();

    let range = Range::Cargo(CargoRange {
        ident: item.get("package").and_then(|package| package.as_str()).filter(|package| *package != name).map(Ident::new),
        requirement: CargoRequirement::from_file_string(version).ok()?,
        // Upgrading the crate keeps the features it's declared with
        parameters: None,
    });

    Some(Declaration {
        source: DeclarationSource::CargoManifest(table.join(".")),
        workspace: Some(workspace.name.clone()),
        file_path: manifest_path.clone(),
        field_path: zpm_parsers::Path::from_segments([table, &[name.to_string()]].concat()),
        ident: Ident::new(name),
        range,
        scope: scope.clone(),
    })
}

// ---------------------------------------------------------------------------
// What to add
// ---------------------------------------------------------------------------

/// The crates a crate can depend on by path: those of its island.
struct Siblings<'a> {
    workspace: &'a Workspace,
    others: Vec<&'a Workspace>,
    cargo_workspace: &'a CargoWorkspace,
}

impl<'a> Siblings<'a> {
    fn read(project: &'a Project, workspace: &'a Workspace) -> Result<Self, Error> {
        let island_id = workspace.island.as_ref()
            .expect("Assertion failed: The crate should be in an island");

        let cargo_workspace
            = project.cargo_workspace(island_id)?;

        let others = project.workspaces.iter()
            .filter(|member| member.island.as_ref() == Some(island_id) && member.rel_path != workspace.rel_path)
            .collect();

        Ok(Self {workspace, others, cargo_workspace})
    }

    fn find(&self, ident: &Ident) -> Option<&'a Workspace> {
        self.others.iter().copied()
            .find(|member| &member.name == ident)
    }

    fn source(&self, sibling: &Workspace, requirement: Option<CargoRequirement>) -> Result<WrittenSource, Error> {
        Ok(WrittenSource::Path {
            path: sibling.path.relative_to(&self.workspace.path)?.to_file_string(),
            requirement: requirement.map(|requirement| format_requirement(&requirement)),
        })
    }

    /// The requirement the crates of the project use the most for a crate
    /// of the registry.
    fn most_used_requirement(&self, crate_name: &str) -> Option<CargoRequirement> {
        let mut occurrences
            = BTreeMap::new();

        for dependency in self.cargo_workspace.members.iter().flat_map(|member| &member.dependencies) {
            if let CargoDependencySource::Registry {requirement, registry: None} = &dependency.source {
                if dependency.crate_name() == crate_name {
                    *occurrences.entry(requirement).or_insert(0) += 1;
                }
            }
        }

        occurrences.into_iter()
            .max_by_key(|(_, count)| *count)
            .map(|(requirement, _)| requirement.clone())
    }
}

enum RequestedSource {
    /// Whatever the name stands for: a crate of the project, or else one
    /// of the registry.
    Any,

    Registry {
        crate_name: Option<Ident>,
        requirement: Option<CargoRequirement>,
    },

    /// A crate of a repository, either the way the Cargo ecosystem writes it
    /// or the way the other git dependencies are.
    Git {
        crate_name: Option<Ident>,
        source: CargoGitSource,
        requirement: Option<CargoRequirement>,
    },
    Repository(GitRange),

    /// A crate of the project (`workspace:`).
    Sibling(Range),
}

const UNSUPPORTED_RANGE: &str = "only the crates of the registry, of git repositories, and of the project can be added to a Cargo.toml";
const UNNAMED_CRATE: &str = "the crate must be named, as in `<crate>@<url>`; a repository can have several of them";

/// A dependency as asked for on the command line.
struct CrateRequest {
    name: Ident,
    source: RequestedSource,
    parameters: CargoRangeParameters,
}

impl CrateRequest {
    fn parse(descriptor: &LooseDescriptor) -> Result<Self, String> {
        let parse_requirement = |requirement: &str| CargoRequirement::from_file_string(requirement)
            .map_err(|err| err.to_string());

        let registry = |crate_name: Option<Ident>, requirement: Option<CargoRequirement>| {
            RequestedSource::Registry {crate_name, requirement}
        };

        let (name, source, parameters) = match descriptor {
            LooseDescriptor::Ident(params) => {
                (&params.ident, RequestedSource::Any, None)
            },

            // The `@` of an URL can be mistaken for the one of a selector
            LooseDescriptor::Cargo(params) if params.ident.as_str().starts_with("git+") => {
                return Err(UNNAMED_CRATE.to_string());
            },

            LooseDescriptor::Cargo(params) if params.selector.as_ref().is_some_and(|selector| selector.starts_with("git+")) => {
                let range
                    = [params.selector.as_deref(), params.parameters.as_deref()].into_iter().flatten().collect::<Vec<_>>().join("#");

                let Ok(Range::CargoGit(range)) = Range::from_file_string(&format!("cargo:{range}")) else {
                    return Err(format!("`{range}` isn't a valid git repository for a crate"));
                };

                (&params.ident, RequestedSource::Git {crate_name: None, source: range.source, requirement: range.requirement}, range.parameters)
            },

            LooseDescriptor::Cargo(params) => {
                let requirement = params.selector.as_deref()
                    .map(parse_requirement)
                    .transpose()?;

                let parameters = params.parameters.as_deref()
                    .map(CargoRangeParameters::from_file_string)
                    .transpose()
                    .map_err(|err| err.to_string())?;

                (&params.ident, registry(None, requirement), parameters)
            },

            LooseDescriptor::Descriptor(params) => {
                let ident
                    = &params.descriptor.ident;

                match &params.descriptor.range {
                    Range::Cargo(CargoRange {ident: crate_name, requirement, parameters}) => {
                        (ident, registry(crate_name.clone(), Some(requirement.clone())), parameters.clone())
                    },

                    // Read again from what was typed: `1.2` doesn't have
                    // the same meaning for Cargo as it has for npm
                    Range::AnonymousSemver(params) => {
                        (ident, registry(None, Some(parse_requirement(params.range.source.as_str())?)), None)
                    },

                    Range::AnonymousTag(params) if params.tag.as_str() == "latest" => {
                        (ident, registry(None, None), None)
                    },

                    Range::AnonymousTag(_) if descriptor.is_crate() => {
                        (ident, registry(descriptor.renamed_crate(), None), None)
                    },

                    Range::AnonymousTag(_) => {
                        return Err("the crates don't have tags".to_string());
                    },

                    range if range.is_workspace() => {
                        (ident, RequestedSource::Sibling(range.clone()), None)
                    },

                    Range::CargoGit(CargoGitRange {ident: crate_name, source, requirement, parameters}) => {
                        (ident, RequestedSource::Git {crate_name: crate_name.clone(), source: source.clone(), requirement: requirement.clone()}, parameters.clone())
                    },

                    Range::Git(params) => {
                        (ident, RequestedSource::Repository(params.git.clone()), None)
                    },

                    _ => {
                        return Err(UNSUPPORTED_RANGE.to_string());
                    },
                }
            },

            LooseDescriptor::Range(params) if matches!(params.range, Range::Git(_) | Range::CargoGit(_)) => {
                return Err(UNNAMED_CRATE.to_string());
            },

            LooseDescriptor::Jsr(_) | LooseDescriptor::Range(_) => {
                return Err(UNSUPPORTED_RANGE.to_string());
            },
        };

        if name.scope().is_some() {
            return Err("the names of the crates don't have scopes".to_string());
        }

        Ok(Self {
            name: name.clone(),
            source,
            parameters: parameters.unwrap_or_default(),
        })
    }
}

enum WrittenSource {
    Registry {
        requirement: String,
    },

    Path {
        path: String,
        requirement: Option<String>,
    },

    Git {
        source: CargoGitSource,
        requirement: Option<String>,
    },

    /// The `[workspace.dependencies]` of the root manifest.
    Inherited,
}

/// The source that Cargo has for a repository given like the other git
/// dependencies. The inner error is the reason why it can't have any.
async fn resolve_repository(context: &InstallContext<'_>, range: &GitRange) -> Result<Result<CargoGitSource, String>, Error> {
    if range.prepare_params != PrepareParams::default() {
        return Ok(Err("the crates of a repository are found by their name, not by `cwd` nor `workspace`".to_string()));
    }

    let url = match &range.repo {
        GitSource::GitHub {owner, repository} => {
            format!("https://github.com/{owner}/{repository}")
        },

        GitSource::Url(url) => {
            let url
                = url.strip_prefix("git+").unwrap_or(url);

            // Cargo doesn't have the short form of the SSH URLs
            match url.split_once(':') {
                Some((host, path)) if !path.starts_with("//") => format!("ssh://{host}/{}", path.trim_start_matches('/')),
                _ => url.to_string(),
            }
        },
    };

    let source = match CargoGitSource::new(&url, CargoGitSelector::DefaultBranch) {
        Ok(source) => source,
        Err(err) => return Ok(Err(err.to_string())),
    };

    let selector = match &range.treeish {
        GitTreeish::Head(head) if head == "HEAD" => CargoGitSelector::DefaultBranch,
        GitTreeish::Head(head) => CargoGitSelector::Branch(head.clone()),
        GitTreeish::Tag(tag) => CargoGitSelector::Tag(tag.clone()),
        GitTreeish::Commit(commit) => CargoGitSelector::Rev(commit.clone()),
        GitTreeish::AnythingGoes(name) => git::identify_cargo_selector(context, &repository(&source), name).await?,

        GitTreeish::Semver(_) => {
            return Ok(Err("Cargo can't pick the tag of a repository from a range".to_string()));
        },
    };

    Ok(CargoGitSource::new(&url, selector).map_err(|err| err.to_string()))
}

/// A dependency as it's written in the manifest.
struct WrittenDependency {
    name: String,

    /// The name of the crate, when the dependency renames it.
    package: Option<String>,

    source: WrittenSource,
    parameters: CargoRangeParameters,
}

/// Decides of what to write for a request. The inner error is the reason
/// why the manifest can't have it.
async fn resolve_request(context: &InstallContext<'_>, siblings: &Siblings<'_>, document: &DocumentMut, tables: &[TablePath], request: CrateRequest, options: &ResolveOptions) -> Result<Result<WrittenDependency, String>, Error> {
    let project = context.project
        .expect("The project is required to add dependencies");

    let CrateRequest {name, source, parameters}
        = request;

    let existing = tables.iter()
        .filter_map(|table| get_table(document, table)?.get(name.as_str()))
        .collect::<Vec<_>>();

    // Upgrading a dependency that's declared by the crate itself leaves it
    // there
    let can_inherit
        = siblings.cargo_workspace.shared_dependencies.contains(name.as_str())
            && existing.iter().all(|item| item.get("workspace").is_some());

    let dependency = |name: &Ident, crate_name: &str, source: WrittenSource| Ok(Ok(WrittenDependency {
        name: name.to_file_string(),
        package: (crate_name != name.as_str()).then(|| crate_name.to_string()),
        source,
        parameters: parameters.clone(),
    }));

    // The name of a renamed dependency isn't the one of a crate
    let existing_crate_name = || existing.iter()
        .find_map(|item| item.get("package")?.as_str())
        .map_or_else(|| name.clone(), Ident::new);

    let (crate_name, requirement) = match source {
        RequestedSource::Any | RequestedSource::Registry {crate_name: None, requirement: None} if can_inherit => {
            return dependency(&name, name.as_str(), WrittenSource::Inherited);
        },

        RequestedSource::Any => {
            if let Some(sibling) = siblings.find(&name) {
                return dependency(&name, name.as_str(), siblings.source(sibling, None)?);
            }

            (None, None)
        },

        RequestedSource::Registry {crate_name, requirement} => {
            (crate_name, requirement)
        },

        RequestedSource::Git {crate_name, source, requirement} => {
            let requirement
                = requirement.map(|requirement| format_requirement(&requirement));

            return dependency(&name, crate_name.unwrap_or_else(existing_crate_name).as_str(), WrittenSource::Git {source, requirement});
        },

        RequestedSource::Repository(range) => {
            let source = match resolve_repository(context, &range).await? {
                Ok(source) => source,
                Err(reason) => return Ok(Err(reason)),
            };

            return dependency(&name, existing_crate_name().as_str(), WrittenSource::Git {source, requirement: None});
        },

        RequestedSource::Sibling(range) => {
            let sibling = match &range {
                Range::WorkspaceIdent(params) => siblings.find(&params.ident),
                Range::WorkspacePath(params) => siblings.others.iter().copied().find(|member| member.rel_path == params.path),
                _ => siblings.find(&name),
            };

            let Some(sibling) = sibling else {
                return Ok(Err("it isn't another crate of the same island".to_string()));
            };

            let requirement = match &range {
                Range::WorkspaceSemver(params) => match CargoRequirement::from_file_string(params.range.source.as_str()) {
                    Ok(requirement) => Some(requirement),
                    Err(err) => return Ok(Err(err.to_string())),
                },

                _ => None,
            };

            return dependency(&name, sibling.name.as_str(), siblings.source(sibling, requirement)?);
        },
    };

    let crate_name
        = crate_name.unwrap_or_else(existing_crate_name);

    let requirement = match requirement {
        Some(requirement) => format_requirement(&requirement),

        None => {
            let reused = (options.allow_reuse && project.config.settings.prefer_reuse.value)
                .then(|| siblings.most_used_requirement(crate_name.as_str()))
                .flatten();

            match reused {
                Some(requirement) => format_requirement(&requirement),

                None => {
                    if !options.resolve_tags {
                        return Ok(Err("the crates don't have tags to keep".to_string()));
                    }

                    format_requirement(&resolvers::cargo::resolve_latest(context, &options.scope, &crate_name, options.range_kind).await?)
                },
            }
        },
    };

    dependency(&name, crate_name.as_str(), WrittenSource::Registry {requirement})
}

/// Cargo's manifests usually leave out the caret, which is implied.
fn format_requirement(requirement: &CargoRequirement) -> String {
    let requirement
        = requirement.as_str();

    match requirement.strip_prefix('^') {
        Some(version) if !requirement.contains(',') => version.to_string(),
        _ => requirement.to_string(),
    }
}

// ---------------------------------------------------------------------------
// The manifest
// ---------------------------------------------------------------------------

type TablePath = Vec<String>;

/// Cargo still accepts the names with an underscore in the older editions.
const NORMAL_TABLES: &[&str] = &["dependencies"];
const BUILD_TABLES: &[&str] = &["build-dependencies", "build_dependencies"];
const DEV_TABLES: &[&str] = &["dev-dependencies", "dev_dependencies"];

fn get_table<'a>(document: &'a DocumentMut, path: &[String]) -> Option<&'a dyn TableLike> {
    let mut item
        = document.as_item();

    for segment in path {
        item = item.get(segment)?;
    }

    item.as_table_like()
}

fn get_table_mut<'a>(document: &'a mut DocumentMut, path: &[String]) -> Option<&'a mut dyn TableLike> {
    let mut item
        = document.as_item_mut();

    for segment in path {
        item = item.get_mut(segment)?;
    }

    item.as_table_like_mut()
}

/// The dependency tables the manifest has, including the ones of its
/// `[target.<target>]` tables.
fn dependency_tables(document: &DocumentMut) -> Vec<TablePath> {
    let mut parents
        = vec![vec![]];

    if let Some(targets) = document.get("target").and_then(|item| item.as_table_like()) {
        parents.extend(targets.iter().map(|(target, _)| vec!["target".to_string(), target.to_string()]));
    }

    parents.into_iter()
        .flat_map(|parent| [NORMAL_TABLES, BUILD_TABLES, DEV_TABLES].concat().into_iter()
            .map(move |name| [parent.clone(), vec![name.to_string()]].concat()))
        .filter(|path| get_table(document, path).is_some())
        .collect()
}

/// The tables to write a dependency in: all of those that already list it,
/// or the main one of its kind.
fn target_tables(document: &DocumentMut, name: &Ident, options: &AddOptions) -> Vec<TablePath> {
    let kinds = match (options.dev, options.optional) {
        (true, _) => DEV_TABLES.to_vec(),
        (false, true) => [NORMAL_TABLES, BUILD_TABLES].concat(),
        (false, false) => [NORMAL_TABLES, BUILD_TABLES, DEV_TABLES].concat(),
    };

    let tables = dependency_tables(document).into_iter()
        .filter(|path| path.last().is_some_and(|name| kinds.contains(&name.as_str())))
        .collect::<Vec<_>>();

    let existing = tables.iter()
        .filter(|path| get_table(document, path).is_some_and(|table| table.contains_key(name.as_str())))
        .cloned()
        .collect::<Vec<_>>();

    if !existing.is_empty() {
        return existing;
    }

    let main_names = match options.dev {
        true => DEV_TABLES,
        false => NORMAL_TABLES,
    };

    let main_table = tables.into_iter()
        .find(|path| path.len() == 1 && main_names.contains(&path[0].as_str()))
        .unwrap_or_else(|| vec![main_names[0].to_string()]);

    vec![main_table]
}

/// Sets a key, keeping the comments and spaces around it when it's already
/// there.
fn set_key(table: &mut dyn TableLike, key: &str, value: impl Into<Value>) {
    let mut value
        = value.into();

    if let Some(existing) = table.get_mut(key).and_then(|item| item.as_value_mut()) {
        *value.decor_mut() = existing.decor().clone();
        *existing = value;
        return;
    }

    table.insert(key, Item::Value(value));
}

fn remove_keys(table: &mut dyn TableLike, keys: &[&str]) {
    for key in keys {
        table.remove(key);
    }
}

fn apply_dependency(entry: &mut dyn TableLike, dependency: &WrittenDependency, optional: bool) {
    const SELECTOR_KEYS: &[&str]
        = &["branch", "tag", "rev"];

    if !matches!(dependency.source, WrittenSource::Git {..}) {
        remove_keys(entry, &["git"]);
        remove_keys(entry, SELECTOR_KEYS);
    }

    match &dependency.source {
        WrittenSource::Registry {requirement} => {
            remove_keys(entry, &["workspace", "path"]);
            set_key(entry, "version", requirement.as_str());
        },

        WrittenSource::Path {path, requirement} => {
            // The requirement was about another crate
            if !entry.contains_key("path") {
                remove_keys(entry, &["version"]);
            }

            remove_keys(entry, &["workspace", "registry", "registry-index"]);

            if let Some(requirement) = requirement {
                set_key(entry, "version", requirement.as_str());
            }

            set_key(entry, "path", path.as_str());
        },

        WrittenSource::Git {source, requirement} => {
            // The requirement was about another crate
            if !entry.contains_key("git") {
                remove_keys(entry, &["version"]);
            }

            remove_keys(entry, &["workspace", "path", "registry", "registry-index"]);
            set_key(entry, "git", source.url());

            let selector
                = source.selector().as_field();

            for key in SELECTOR_KEYS {
                match selector {
                    Some((selector_key, value)) if selector_key == *key => set_key(entry, key, value),
                    _ => remove_keys(entry, &[key]),
                }
            }

            if let Some(requirement) = requirement {
                set_key(entry, "version", requirement.as_str());
            }
        },

        WrittenSource::Inherited => {
            set_key(entry, "workspace", true);
        },
    }

    match &dependency.package {
        Some(package) => set_key(entry, "package", package.as_str()),
        None => remove_keys(entry, &["package"]),
    }

    if !dependency.parameters.default_features() {
        remove_keys(entry, &["default_features"]);
        set_key(entry, "default-features", false);
    }

    if dependency.parameters.features().next().is_some() {
        if entry.get("features").and_then(|item| item.as_array()).is_none() {
            set_key(entry, "features", Array::new());
        }

        let features = entry.get_mut("features")
            .and_then(|item| item.as_array_mut())
            .expect("Assertion failed: The features should have been set");

        for feature in dependency.parameters.features() {
            if !features.iter().any(|existing| existing.as_str() == Some(feature)) {
                features.push(feature);
            }
        }
    }

    if optional {
        set_key(entry, "optional", true);
    }
}

/// Adds the dependency to a table, or updates it there: what the request
/// doesn't mention (its features, typically) is kept. None if one of the
/// items on the way isn't a table.
fn write_dependency(document: &mut DocumentMut, path: &[String], dependency: &WrittenDependency, optional: bool) -> Option<()> {
    if get_table(document, path).is_none() {
        // Only the tables at the root of the document can be missing
        let [name] = path else {
            return None;
        };

        if document.contains_key(name) {
            return None;
        }

        document.insert(name, toml_edit::table());
    }

    let table
        = get_table_mut(document, path)?;

    if let Some(entry) = table.get_mut(&dependency.name).and_then(|item| item.as_inline_table_mut()) {
        // The space before the closing brace belongs to the last value,
        // which may not stay the last one
        let suffix = entry.iter_mut().last()
            .and_then(|(_, value)| {
                let suffix = value.decor().suffix().cloned();
                value.decor_mut().set_suffix("");
                suffix
            });

        apply_dependency(entry, dependency, optional);

        if let (Some(suffix), Some((_, value))) = (suffix, entry.iter_mut().last()) {
            value.decor_mut().set_suffix(suffix);
        }

        return Some(());
    }

    if let Some(entry) = table.get_mut(&dependency.name).and_then(|item| item.as_table_like_mut()) {
        apply_dependency(entry, dependency, optional);
        return Some(());
    }

    let mut entry
        = InlineTable::new();

    apply_dependency(&mut entry, dependency, optional);

    let value: Value = match entry.get("version").and_then(|version| version.as_str()) {
        Some(version) if entry.len() == 1 => version.into(),
        _ => entry.into(),
    };

    let is_new
        = !table.contains_key(&dependency.name);
    let is_sorted
        = table.iter().is_sorted_by_key(|(name, _)| name);

    set_key(table, &dependency.name, value);

    if is_new && is_sorted {
        table.sort_values();
    }

    Some(())
}

/// Returns whether anything was removed.
fn remove_from_document(document: &mut DocumentMut, is_removed: impl Fn(&str) -> bool) -> bool {
    let mut removed
        = BTreeSet::new();

    for path in dependency_tables(document) {
        let Some(table) = get_table_mut(document, &path) else {
            continue;
        };

        let names = table.iter()
            .map(|(name, _)| name.to_string())
            .filter(|name| is_removed(name))
            .collect::<Vec<_>>();

        for name in &names {
            table.remove(name);
        }

        // The tables left empty go away as well, from the innermost one
        if !names.is_empty() {
            for len in (1..=path.len()).rev() {
                if !get_table(document, &path[..len]).is_some_and(|table| table.is_empty()) {
                    break;
                }

                if let Some(parent) = get_table_mut(document, &path[..len - 1]) {
                    parent.remove(&path[len - 1]);
                }
            }
        }

        removed.extend(names);
    }

    remove_from_features(document, &removed);

    !removed.is_empty()
}

/// Cargo refuses the manifests whose features enable something of a
/// dependency they don't have.
fn remove_from_features(document: &mut DocumentMut, removed: &BTreeSet<String>) {
    let Some(features) = document.get_mut("features").and_then(|item| item.as_table_like_mut()) else {
        return;
    };

    let names = features.iter()
        .map(|(name, _)| name.to_string())
        .collect::<BTreeSet<_>>();

    for (_, item) in features.iter_mut() {
        let Some(values) = item.as_array_mut() else {
            continue;
        };

        values.retain(|value| {
            let Some(value) = value.as_str() else {
                return true;
            };

            if let Some(dependency) = value.strip_prefix("dep:") {
                return !removed.contains(dependency);
            }

            match value.split_once('/') {
                Some((dependency, _)) => !removed.contains(dependency.strip_suffix('?').unwrap_or(dependency)),
                None => names.contains(value) || !removed.contains(value),
            }
        });
    }
}

#[cfg(test)]
mod tests {
    use zpm_semver::RangeKind;

    use super::*;

    fn options(dev: bool, optional: bool) -> AddOptions {
        AddOptions {
            dev,
            optional,
            peer: false,
            resolve_options: ResolveOptions {
                active_workspace_ident: Ident::new("app"),
                scope: DependencyScope::default(),
                range_kind: RangeKind::Caret,
                resolve_tags: true,
                allow_reuse: true,
            },
        }
    }

    fn registry(name: &str, package: Option<&str>, requirement: &str, features: &[&str]) -> WrittenDependency {
        WrittenDependency {
            name: name.to_string(),
            package: package.map(|package| package.to_string()),
            source: WrittenSource::Registry {requirement: requirement.to_string()},
            parameters: CargoRangeParameters::new(features, true).unwrap().unwrap_or_default(),
        }
    }

    fn git_crate(name: &str, source: &str, requirement: Option<&str>) -> WrittenDependency {
        WrittenDependency {
            name: name.to_string(),
            package: None,
            source: WrittenSource::Git {
                source: CargoGitSource::from_file_string(source).unwrap(),
                requirement: requirement.map(|requirement| requirement.to_string()),
            },
            parameters: CargoRangeParameters::default(),
        }
    }

    fn add(text: &str, dependency: WrittenDependency, options: &AddOptions) -> String {
        let mut document
            = text.parse::<DocumentMut>().unwrap();

        for table in target_tables(&document, &Ident::new(&dependency.name), options) {
            write_dependency(&mut document, &table, &dependency, options.optional).unwrap();
        }

        document.to_string()
    }

    fn remove(text: &str, name: &str) -> String {
        let mut document
            = text.parse::<DocumentMut>().unwrap();

        remove_from_document(&mut document, |candidate| candidate == name);

        document.to_string()
    }

    #[test]
    fn it_should_add_dependencies() {
        let package = "[package]\nname = \"app\"\n";

        assert_eq!(
            add(package, registry("log", None, "0.4", &[]), &options(false, false)),
            "[package]\nname = \"app\"\n\n[dependencies]\nlog = \"0.4\"\n",
        );

        assert_eq!(
            add(package, registry("ssl", Some("openssl"), "0.10", &["vendored"]), &options(false, true)),
            "[package]\nname = \"app\"\n\n[dependencies]\nssl = { version = \"0.10\", package = \"openssl\", features = [\"vendored\"], optional = true }\n",
        );

        assert_eq!(
            add(package, registry("log", None, "0.4", &[]), &options(true, false)),
            "[package]\nname = \"app\"\n\n[dev-dependencies]\nlog = \"0.4\"\n",
        );
    }

    #[test]
    fn it_should_only_sort_the_sorted_tables() {
        assert_eq!(
            add("[dependencies]\n# A\na = \"1\"\nc = \"1\" # C\n", registry("b", None, "1", &[]), &options(false, false)),
            "[dependencies]\n# A\na = \"1\"\nb = \"1\"\nc = \"1\" # C\n",
        );

        assert_eq!(
            add("[dependencies]\nc = \"1\"\na = \"1\"\n", registry("b", None, "1", &[]), &options(false, false)),
            "[dependencies]\nc = \"1\"\na = \"1\"\nb = \"1\"\n",
        );
    }

    #[test]
    fn it_should_upgrade_dependencies_where_they_are() {
        assert_eq!(
            add("[dependencies]\nlog = \"0.3\" # Logs\n", registry("log", None, "0.4", &[]), &options(false, false)),
            "[dependencies]\nlog = \"0.4\" # Logs\n",
        );

        assert_eq!(
            add("[dependencies]\nserde = { version = \"1.0\", features = [\"derive\"], optional = true }\n", registry("serde", None, "1.2", &["derive", "rc"]), &options(false, false)),
            "[dependencies]\nserde = { version = \"1.2\", features = [\"derive\", \"rc\"], optional = true }\n",
        );

        assert_eq!(
            add("[target.'cfg(unix)'.dependencies]\nlibc = \"0.1\"\n\n[build-dependencies]\nlibc = \"0.1\"\n", registry("libc", None, "0.2", &[]), &options(false, false)),
            "[target.'cfg(unix)'.dependencies]\nlibc = \"0.2\"\n\n[build-dependencies]\nlibc = \"0.2\"\n",
        );

        assert_eq!(
            add("[dependencies.log]\ngit = \"https://example.org/log\"\nbranch = \"main\"\n", registry("log", None, "0.4", &[]), &options(false, false)),
            "[dependencies.log]\nversion = \"0.4\"\n",
        );

        assert_eq!(
            add("[dependencies]\nlog = { version = \"0.4\", features = [\"std\"] } # Logs\n", git_crate("log", "git+https://example.org/log?branch=next", None), &options(false, false)),
            "[dependencies]\nlog = { features = [\"std\"], git = \"https://example.org/log\", branch = \"next\" } # Logs\n",
        );

        assert_eq!(
            add("[dependencies]\nlog = { git = \"https://example.org/log\", branch = \"next\", version = \"0.4\" }\n", git_crate("log", "git+https://example.org/log?tag=v1", None), &options(false, false)),
            "[dependencies]\nlog = { git = \"https://example.org/log\", version = \"0.4\", tag = \"v1\" }\n",
        );

        assert_eq!(
            add("[dependencies]\nlog = \"0.3\"\n", git_crate("log", "git+https://example.org/log", Some("0.4")), &options(false, false)),
            "[dependencies]\nlog = { git = \"https://example.org/log\", version = \"0.4\" }\n",
        );

        assert_eq!(
            add("[dependencies]\nssl = { package = \"openssl\", version = \"0.9\" } # TLS\n", registry("ssl", Some("openssl"), "0.10", &["vendored"]), &options(false, false)),
            "[dependencies]\nssl = { package = \"openssl\", version = \"0.10\", features = [\"vendored\"] } # TLS\n",
        );

        assert_eq!(
            add("[dependencies]\nssl = {package=\"openssl\", version=\"0.9\"}\n", registry("ssl", Some("openssl"), "0.10", &[]), &options(false, false)),
            "[dependencies]\nssl = {package=\"openssl\", version=\"0.10\"}\n",
        );

        // Cargo lets the tests ask for more than what the crate needs
        assert_eq!(
            add("[dependencies]\nlog = \"0.4\"\n", registry("log", None, "0.4", &["std"]), &options(true, false)),
            "[dependencies]\nlog = \"0.4\"\n\n[dev-dependencies]\nlog = { version = \"0.4\", features = [\"std\"] }\n",
        );
    }

    #[test]
    fn it_should_remove_dependencies() {
        assert_eq!(
            remove("[package]\nname = \"app\"\n\n[dependencies]\na = \"1\"\nb = \"1\"\n\n[target.'cfg(unix)'.dependencies]\nb = \"1\"\n", "b"),
            "[package]\nname = \"app\"\n\n[dependencies]\na = \"1\"\n",
        );

        assert_eq!(
            remove("[dependencies]\na = { version = \"1\", optional = true }\nb = \"1\"\n\n[features]\na = [\"dep:a\"]\nfull = [\"a\", \"a?/std\", \"b/std\"]\n", "a"),
            "[dependencies]\nb = \"1\"\n\n[features]\na = []\nfull = [\"a\", \"b/std\"]\n",
        );
    }

    #[test]
    fn it_should_read_requests() {
        let request = |text: &str| {
            let request
                = CrateRequest::parse(&LooseDescriptor::from_file_string(text).unwrap()).unwrap();

            let source = match request.source {
                RequestedSource::Any => "any".to_string(),
                RequestedSource::Sibling(range) => range.to_file_string(),
                RequestedSource::Repository(range) => range.to_file_string(),
                RequestedSource::Git {crate_name, source, requirement} => format!("{:?} {} {:?}", crate_name.map(|name| name.to_file_string()), source.to_file_string(), requirement.map(|requirement| requirement.to_file_string())),
                RequestedSource::Registry {crate_name, requirement} => format!("{:?} {:?}", crate_name.map(|name| name.to_file_string()), requirement.map(|requirement| requirement.to_file_string())),
            };

            format!("{} {} {}", request.name.to_file_string(), source, request.parameters.to_file_string())
        };

        assert_eq!(request("serde"), "serde any ");
        assert_eq!(request("serde@1.2"), "serde None Some(\"^1.2\") ");
        assert_eq!(request("serde@latest"), "serde None None ");
        assert_eq!(request("serde@cargo:=1.2.3#features=rc"), "serde None Some(\"=1.2.3\") features=rc");
        assert_eq!(request("cargo:serde"), "serde None None ");
        assert_eq!(request("cargo:serde@1#features=rc"), "serde None Some(\"^1\") features=rc");
        assert_eq!(request("cargo:serde#default-features=false"), "serde None None default-features=false");
        assert_eq!(request("json@cargo:serde_json"), "json Some(\"serde_json\") None ");
        assert_eq!(request("json@cargo:serde_json@1"), "json Some(\"serde_json\") Some(\"^1\") ");
        assert_eq!(request("core@workspace:^"), "core workspace:^ ");
        assert_eq!(request("foo@https://github.com/bar/foo.git#tag=v1"), "foo github:bar/foo#tag=v1 ");
        assert_eq!(request("foo@cargo:git+https://example.org/foo"), "foo None git+https://example.org/foo None ");
        assert_eq!(request("bar@cargo:foo@git+ssh://git@example.org/foo?branch=next#version=1&features=std"), "bar Some(\"foo\") git+ssh://git@example.org/foo?branch=next Some(\"^1\") features=std");
        assert_eq!(request("cargo:foo@git+ssh://git@example.org/foo?branch=next#version=1&features=std"), "foo None git+ssh://git@example.org/foo?branch=next Some(\"^1\") features=std");
    }

    #[test]
    fn it_should_want_the_name_of_the_crates_of_repositories() {
        for text in ["https://github.com/bar/foo.git", "cargo:git+https://example.org/foo", "cargo:git+ssh://git@example.org/foo"] {
            assert_eq!(CrateRequest::parse(&LooseDescriptor::from_file_string(text).unwrap()).err().as_deref(), Some(UNNAMED_CRATE), "{text}");
        }
    }

    #[test]
    fn it_should_write_requirements_the_way_cargo_does() {
        let requirement = |text: &str| format_requirement(&CargoRequirement::from_file_string(text).unwrap());

        assert_eq!(requirement("^1.2"), "1.2");
        assert_eq!(requirement("1.2"), "1.2");
        assert_eq!(requirement("=1.2.3"), "=1.2.3");
        assert_eq!(requirement(">=1, <2"), ">=1, <2");
        assert_eq!(requirement("*"), "*");
    }
}
