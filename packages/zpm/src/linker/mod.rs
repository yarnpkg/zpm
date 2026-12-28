use std::collections::BTreeMap;

use zpm_config::{IslandLinker, NodeLinker};
use zpm_primitives::{EcosystemName, Locator};
use zpm_utils::Path;

use crate::{
    build::BuildRequests,
    error::Error,
    install::Install,
    project::Project,
};

pub mod helpers;
pub mod nm;
pub mod package_map;
pub mod pnpm;
pub mod pnp;
pub mod unpacked_store;
pub mod venv;

/// The ecosystem whose packages an island linker installs, which is the one
/// of the workspaces of its islands (cf `Workspace::island`).
pub fn island_linker_ecosystem(linker: IslandLinker) -> EcosystemName {
    match linker {
        IslandLinker::NodeModules => EcosystemName::Npm,
        IslandLinker::Venv => EcosystemName::Pypi,
        IslandLinker::Cargo => EcosystemName::Cargo,
    }
}

#[derive(Debug)]
pub struct LinkResult {
    pub packages_by_location: BTreeMap<Path, Locator>,
    pub build_requests: BuildRequests,
}

pub async fn link_project<'a>(project: &'a Project, install: &'a Install) -> Result<LinkResult, Error> {
    cleanup_inactive_linker_artifacts(project)?;

    let mut result = match project.config.settings.node_linker.value {
        NodeLinker::NodeModules
            => nm::link_project_nm(project, install).await?,

        NodeLinker::Pnp
            => pnp::link_project_pnp(project, install).await?,

        NodeLinker::Pnpm
            => pnpm::link_project_pnpm(project, install).await?,
    };

    // Per-island link steps
    for island in &install.resolved_islands {
        match island.linker {
            IslandLinker::NodeModules => {
                let island_result = nm::link_island_nm(project, install, island).await?;
                result.packages_by_location.extend(island_result.packages_by_location);
                result.build_requests.extend(island_result.build_requests);
            },

            // The crates are downloaded, but Cargo isn't told about them yet
            IslandLinker::Cargo => {
                for workspace in &project.workspaces {
                    if island.workspace_idents.contains(&workspace.name) {
                        result.packages_by_location.insert(workspace.rel_path.clone(), workspace.locator());
                    }
                }
            },

            IslandLinker::Venv => {
                let island_result = venv::link_island_venv(project, install, island, &result.packages_by_location).await?;
                result.packages_by_location.extend(island_result.packages_by_location);
                result.build_requests.extend(island_result.build_requests);
            },
        }
    }

    Ok(result)
}

fn cleanup_inactive_linker_artifacts(project: &Project) -> Result<(), Error> {
    let active = project.config.settings.node_linker.value;

    if active != NodeLinker::Pnp {
        for path in [
            project.pnp_path(),
            project.pnp_data_path(),
            project.pnp_loader_path(),
            project.unplugged_path(),
        ] {
            if path.fs_exists() {
                path.fs_rm()?;
            }
        }
    }

    if active == NodeLinker::Pnp {
        let package_map_path
            = project.package_map_path(None);

        if package_map_path.fs_exists() {
            package_map_path.fs_rm()?;
        }
    }

    Ok(())
}
