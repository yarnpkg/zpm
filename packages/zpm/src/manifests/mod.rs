//! The files a workspace declares its dependencies in, and what the commands
//! editing them (`yarn add`, `yarn remove`, `yarn up`) do to each format.

use wax::Glob;
use zpm_primitives::Range;
use zpm_utils::Path;

use crate::{
    declarations::Declaration,
    descriptor_loose::{LooseDescriptor, LooseResolution, ResolveOptions},
    error::Error,
    install::InstallContext,
    manifest::Manifest,
    manifest_update::ManifestUpdate,
    project::{Project, Workspace},
};

pub mod cargo_toml;
pub mod package_json;

pub use cargo_toml::CrateManifest;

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
    /// The name of the manifests of this kind.
    pub fn file_name(self) -> &'static str {
        match self {
            ManifestKind::PackageJson => "package.json",
            ManifestKind::CargoToml => "Cargo.toml",
        }
    }
}

pub struct AddOptions {
    pub dev: bool,
    pub optional: bool,
    pub peer: bool,
    pub resolve_options: ResolveOptions,
}

/// What the commands do to a manifest, whatever its format.
impl WorkspaceManifest {
    pub fn kind(&self) -> ManifestKind {
        match self {
            WorkspaceManifest::PackageJson(_) => ManifestKind::PackageJson,
            WorkspaceManifest::CargoToml(_) => ManifestKind::CargoToml,
        }
    }

    /// The dependencies the manifest declares (cf `Project::list_declarations`).
    /// Some may be in another file than the manifest, which other manifests
    /// may declare as well.
    pub fn declarations(&self, project: &Project, workspace: &Workspace) -> Result<Vec<Declaration>, Error> {
        match self {
            WorkspaceManifest::PackageJson(manifest) => Ok(manifest.declarations(project, workspace)),
            WorkspaceManifest::CargoToml(manifest) => manifest.declarations(project, workspace),
        }
    }

    /// Changes the ranges of some of the declarations of the manifest, which
    /// are in the given file.
    pub fn write_ranges(&self, manifest_update: &mut ManifestUpdate, file_path: &Path, changes: &[&(&Declaration, Range)]) -> Result<(), Error> {
        match self {
            WorkspaceManifest::PackageJson(manifest) => manifest.write_ranges(manifest_update, file_path, changes),
            WorkspaceManifest::CargoToml(manifest) => manifest.write_ranges(manifest_update, file_path, changes),
        }
    }

    /// Adds the dependencies to the manifest of the workspace, or upgrades
    /// those it already lists. Returns what the install must resolve the
    /// dependencies to, when that was decided by the time they're written.
    pub async fn add_dependencies(&self, context: &InstallContext<'_>, workspace: &Workspace, descriptors: &[LooseDescriptor], options: &AddOptions, manifest_update: &mut ManifestUpdate) -> Result<Vec<LooseResolution>, Error> {
        match self {
            WorkspaceManifest::PackageJson(manifest) => manifest.add_dependencies(context, workspace, descriptors, options, manifest_update).await,
            WorkspaceManifest::CargoToml(manifest) => manifest.add_dependencies(context, workspace, descriptors, options, manifest_update).await,
        }
    }

    /// Removes the dependencies matching the patterns from the manifest of
    /// the workspace.
    pub fn remove_dependencies(&self, project: &Project, workspace: &Workspace, patterns: &[&Glob<'_>], manifest_update: &mut ManifestUpdate) -> Result<(), Error> {
        match self {
            WorkspaceManifest::PackageJson(manifest) => manifest.remove_dependencies(project, workspace, patterns, manifest_update),
            WorkspaceManifest::CargoToml(manifest) => manifest.remove_dependencies(workspace, patterns, manifest_update),
        }
    }
}
