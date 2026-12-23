//! The files a workspace declares its dependencies in: what the commands
//! editing them (`yarn add`, `yarn remove`, `yarn up`) do to each format,
//! and what an island gets from them.
//!
//! The type of the manifests of each format implements the `ManifestFormat`
//! trait, in the module of the format. The rest of the codebase goes through
//! `WorkspaceManifest`, `IslandManifests` and `ManifestKind`, which have one
//! variant per format and forward to its implementation; adding a format
//! starts with them, and the compiler then points at everything else that
//! has to know about it.

use std::collections::BTreeMap;

use wax::Glob;
use zpm_primitives::{Descriptor, EcosystemName, Ident, PeerRange, Range};
use zpm_utils::Path;

use crate::{
    cargo::workspace::IslandCrates,
    declarations::Declaration,
    descriptor_loose::{LooseDescriptor, LooseResolution, ResolveOptions},
    ecosystems::Requirement,
    error::Error,
    install::InstallContext,
    island::ResolvedIsland,
    manifest::Manifest,
    manifest_update::ManifestUpdate,
    project::{Project, Workspace},
};

pub mod cargo_toml;
pub mod package_json;

pub use cargo_toml::CrateManifest;

/// What a workspace of an island gives its solver.
#[derive(Clone, Debug, Default)]
pub struct WorkspaceDependencies {
    /// The dependencies as the manifest declares them, when the rules of
    /// the project apply to them.
    pub declared: Option<BTreeMap<Ident, Descriptor>>,

    /// The dependencies, once the rules of the project got applied to them.
    pub normalized: BTreeMap<Ident, Descriptor>,

    /// What the workspace requires instead, when its dependencies have more
    /// to them than a package and its versions.
    pub requirements: Option<(EcosystemName, Vec<Requirement>)>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DependencyKind {
    Regular,
    Optional,
    Dev,
}

/// A dependency a manifest declares, its peer dependencies aside.
#[derive(Clone, Debug)]
pub struct DeclaredDependency {
    pub kind: DependencyKind,
    pub descriptor: Descriptor,
}

#[derive(Clone, Debug)]
pub struct WorkspaceDependency<'a> {
    pub workspace: &'a Workspace,

    /// What the dependency is declared as; none for the peer dependencies.
    /// It may not lead to the workspace: the dependencies named after a
    /// workspace are about it too, for whoever checks their range.
    pub declared: Option<DeclaredDependency>,
}

pub struct AddOptions {
    pub dev: bool,
    pub optional: bool,
    pub peer: bool,
    pub resolve_options: ResolveOptions,
}

// The trait is only called on the types of this module, never on a type
// parameter, which is what lets the compiler tell whether the futures can
// be sent across threads
#[allow(async_fn_in_trait)]
pub trait ManifestFormat {
    const KIND: ManifestKind;

    const FILE_NAME: &'static str;

    /// What an island installing the manifests of this format knows about
    /// them all, besides what each of them says.
    type Island: Clone + std::fmt::Debug;

    /// Gathers what the island needs from its workspaces.
    fn describe_island(project: &Project, island_id: &str, workspaces: &[&Workspace]) -> Result<Self::Island, Error>;

    /// What a workspace of the island gives its solver.
    fn island_dependencies(&self, ctx: &InstallContext<'_>, island: &ResolvedIsland, described: &Self::Island, workspace: &Workspace) -> Result<WorkspaceDependencies, Error>;

    /// The dependencies the manifest declares.
    fn dependencies(&self) -> Vec<DeclaredDependency>;

    /// The peer dependencies the manifest declares.
    fn peer_dependencies(&self) -> Vec<(Ident, PeerRange)> {
        vec![]
    }

    /// What a workspace gives the islands it isn't part of, which depend on
    /// it (path dependencies between Python projects, for example).
    fn foreign_dependencies(&self, ctx: &InstallContext<'_>, workspace: &Workspace) -> Result<BTreeMap<Ident, Descriptor>, Error>;

    /// Adds the dependencies to the manifest of the workspace, or upgrades
    /// those it already lists. Returns what the install must resolve the
    /// dependencies to, when that was decided by the time they're written.
    async fn add_dependencies(&self, context: &InstallContext<'_>, workspace: &Workspace, descriptors: &[LooseDescriptor], options: &AddOptions, manifest_update: &mut ManifestUpdate) -> Result<Vec<LooseResolution>, Error>;

    /// Where the manifest declares its dependencies. Some may be in another
    /// file than the manifest, which other manifests may declare as well.
    fn declarations(&self, project: &Project, workspace: &Workspace) -> Result<Vec<Declaration>, Error>;

    /// Changes the ranges of some of the declarations of the manifest, which
    /// are in the given file.
    fn write_ranges(&self, manifest_update: &mut ManifestUpdate, file_path: &Path, changes: &[&(&Declaration, Range)]) -> Result<(), Error>;

    /// Removes the dependencies matching the patterns from the manifest of
    /// the workspace.
    fn remove_dependencies(&self, project: &Project, workspace: &Workspace, patterns: &[&Glob<'_>], manifest_update: &mut ManifestUpdate) -> Result<(), Error>;
}

/// Evaluates an expression for the format of a value, with the given name
/// standing for its implementation. Every format has an arm here.
macro_rules! dispatch {
    (match $value:expr; $enum:ident $(($binding:pat))?, $format:ident => $body:expr) => {
        match $value {
            $enum::PackageJson $(($binding))? => {
                #[allow(unused)]
                type $format = Manifest;
                $body
            },

            $enum::CargoToml $(($binding))? => {
                #[allow(unused)]
                type $format = CrateManifest;
                $body
            },
        }
    };
}

/// What a workspace is, as its manifest tells: the file it declares its
/// dependencies in, with what it says. A folder can't have two of them: it
/// would have to be installed by two linkers at once.
#[derive(Debug, Clone)]
pub enum WorkspaceManifest {
    PackageJson(Manifest),

    /// The crates are only workspaces when the project has a Cargo island
    CargoToml(CrateManifest),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum ManifestKind {
    PackageJson,
    CargoToml,
}

impl ManifestKind {
    pub fn file_name(self) -> &'static str {
        dispatch!(match self; ManifestKind, F => F::FILE_NAME)
    }
}

/// What an island knows about the manifests it installs, as gathered by
/// their format.
#[derive(Clone, Debug)]
pub enum IslandManifests {
    PackageJson(<Manifest as ManifestFormat>::Island),
    CargoToml(<CrateManifest as ManifestFormat>::Island),
}

impl IslandManifests {
    pub fn describe(kind: ManifestKind, project: &Project, island_id: &str, workspaces: &[&Workspace]) -> Result<Self, Error> {
        Ok(match kind {
            ManifestKind::PackageJson => IslandManifests::PackageJson(Manifest::describe_island(project, island_id, workspaces)?),
            ManifestKind::CargoToml => IslandManifests::CargoToml(CrateManifest::describe_island(project, island_id, workspaces)?),
        })
    }

    pub fn kind(&self) -> ManifestKind {
        dispatch!(match self; IslandManifests(_), F => F::KIND)
    }

    /// The crates of the island, for the ones installing them.
    pub fn crates(&self) -> Option<&IslandCrates> {
        match self {
            IslandManifests::CargoToml(crates) => Some(crates),
            _ => None,
        }
    }

    /// What a workspace of the island gives its solver. The workspaces of an
    /// island all have the manifest of its format, being of its ecosystem.
    pub fn island_dependencies(&self, ctx: &InstallContext<'_>, island: &ResolvedIsland, workspace: &Workspace) -> Result<WorkspaceDependencies, Error> {
        match (self, &workspace.manifest) {
            (IslandManifests::PackageJson(described), WorkspaceManifest::PackageJson(manifest)) => manifest.island_dependencies(ctx, island, described, workspace),
            (IslandManifests::CargoToml(described), WorkspaceManifest::CargoToml(manifest)) => manifest.island_dependencies(ctx, island, described, workspace),
            _ => panic!("Assertion failed: The islands should only own the manifests of their format"),
        }
    }
}

impl WorkspaceManifest {
    pub fn kind(&self) -> ManifestKind {
        dispatch!(match self; WorkspaceManifest(_), F => F::KIND)
    }

    pub fn dependencies(&self) -> Vec<DeclaredDependency> {
        dispatch!(match self; WorkspaceManifest(manifest), F => manifest.dependencies())
    }

    pub fn peer_dependencies(&self) -> Vec<(Ident, PeerRange)> {
        dispatch!(match self; WorkspaceManifest(manifest), F => manifest.peer_dependencies())
    }

    pub fn declarations(&self, project: &Project, workspace: &Workspace) -> Result<Vec<Declaration>, Error> {
        dispatch!(match self; WorkspaceManifest(manifest), F => manifest.declarations(project, workspace))
    }

    pub fn write_ranges(&self, manifest_update: &mut ManifestUpdate, file_path: &Path, changes: &[&(&Declaration, Range)]) -> Result<(), Error> {
        dispatch!(match self; WorkspaceManifest(manifest), F => manifest.write_ranges(manifest_update, file_path, changes))
    }

    pub async fn add_dependencies(&self, context: &InstallContext<'_>, workspace: &Workspace, descriptors: &[LooseDescriptor], options: &AddOptions, manifest_update: &mut ManifestUpdate) -> Result<Vec<LooseResolution>, Error> {
        dispatch!(match self; WorkspaceManifest(manifest), F => manifest.add_dependencies(context, workspace, descriptors, options, manifest_update).await)
    }

    pub fn remove_dependencies(&self, project: &Project, workspace: &Workspace, patterns: &[&Glob<'_>], manifest_update: &mut ManifestUpdate) -> Result<(), Error> {
        dispatch!(match self; WorkspaceManifest(manifest), F => manifest.remove_dependencies(project, workspace, patterns, manifest_update))
    }

    pub fn foreign_dependencies(&self, ctx: &InstallContext<'_>, workspace: &Workspace) -> Result<BTreeMap<Ident, Descriptor>, Error> {
        dispatch!(match self; WorkspaceManifest(manifest), F => manifest.foreign_dependencies(ctx, workspace))
    }
}
