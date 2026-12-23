use std::collections::BTreeMap;
use std::process::ExitStatus;

use clipanion::cli;
use futures::FutureExt;
use zpm_utils::{exit_status_from_code, ToFileString};

use zpm_primitives::EcosystemName;
use crate::{
    declarations::Declaration,
    descriptor_loose::ResolveOptions,
    ecosystems::DependencyScope,
    error::Error,
    install::InstallContext,
    project::{InstallMode, Project},
    upgrade_interactive::{self, CellsFuture, Model, Outcome},
};

/// Open the interface to upgrade the dependencies
///
/// This command opens an interactive interface listing the dependencies of the project, along with the versions they can be upgraded to. Each
/// dependency is listed once per range it's declared with, whichever workspaces declare it, and three versions are offered for each of them:
///
/// - **Current** is the range it's currently declared with, which is selected by default.
///
/// - **Range** is the newest version that this range accepts. A range that's a version (`1.2.0`) is considered to accept the versions its caret
///   range would (`^1.2.0`).
///
/// - **Latest** is the latest release of the package, the one `yarn up` would upgrade it to.
///
/// The suggested ranges keep the modifier of the current range (`^`, `~`, or none at all); those replacing a range without one, such as a tag
/// or a complex range, get the modifier of `defaultSemverRangePrefix`. They're colored according to the first part of the version that
/// changes: red for the major version, yellow for the minor one, and green for the patch. A version that wouldn't change anything isn't
/// offered, and the dependencies that have nothing to offer aren't listed at all.
///
/// Use the up and down arrows to move from a dependency to the next, and the left and right arrows to pick a version for it; `c`, `r`, and `l`
/// pick the current version, the newest version in range, or the latest release for all the dependencies at once. Press enter to apply the
/// selected upgrades and run the install, or ctrl-c (or escape) to leave without changing anything.
///
/// The versions are resolved while the interface is open, like `yarn up` resolves them: they come from the same registries, and follow
/// `npmMinimalAgeGate`, `npmTrustPolicy`, and `npmPreapprovedPackages` (`--no-time-gate` and `--no-trust-gate` respectively disable the
/// minimal age gate and the trust policy for the command, as in `yarn up`). Once picked, the upgrades are applied the same way `yarn up`
/// applies them:
///
/// - The `dependencies`, `devDependencies`, and `optionalDependencies` of the workspaces are listed, and so are the entries of the workspace
///   profiles (`workspaceProfiles`), which upgrade along with the workspaces that declare the same range. `peerDependencies` are left out.
///
/// - The entries of the catalogs (`catalog`, `catalogs`) are listed on their own rows, labeled with their catalog, and only change when they're
///   picked; the `catalog:` references that use them are left unchanged.
///
/// - Aliases (`npm:other@^1.0.0`) keep pointing to the same package, and `jsr:` and `builtin:` ranges keep their protocol.
///
/// - `patch:` ranges keep their patch, and are labeled as patched: the versions offered are those of the package the patch applies to.
///
/// - Dependencies on the workspaces of the project, and the ranges that don't select among versions (`workspace:`, git repositories, URLs,
///   `file:`, `link:`, `portal:`, `exec:`) aren't listed.
///
/// The manifests and the configuration file are updated before running the install. If the install fails before the lockfile is updated, they
/// are restored to what they were before the command.
///
/// If the `--mode=<mode>` option is set, Yarn will change which artifacts are generated, the same way it does for `yarn install`.
///
/// This command requires an interactive terminal; `yarn up` upgrades dependencies without one. Set the `NO_COLOR` environment variable to use the
/// colors of the terminal instead of the Yarn theme.
///
/// ## Examples
///
/// Open the upgrade interface
///
/// `yarn upgrade-interactive`
///
#[cli::command]
#[cli::path("upgrade-interactive")]
#[cli::category("Dependency management")]
pub struct UpgradeInteractive {
    /// Disable the minimum release age check for this command
    #[cli::option("--no-time-gate", default = false)]
    no_time_gate: bool,

    /// Disable the trust downgrade check (`npmTrustPolicy`) for this command
    #[cli::option("--no-trust-gate", default = false)]
    no_trust_gate: bool,

    /// Select which install artifacts Yarn should generate
    #[cli::option("--mode")]
    mode: Option<InstallMode>,
}

impl UpgradeInteractive {
    pub async fn execute(&self) -> Result<ExitStatus, Error> {
        if !std::io::IsTerminal::is_terminal(&std::io::stdout()) || !std::io::IsTerminal::is_terminal(&std::io::stdin()) {
            return Err(Error::UpgradeInteractiveRequiresTerminal);
        }

        let mut project
            = Project::new(None).await?;

        if self.no_time_gate {
            project.config.settings.disable_age_gate();
        }

        if self.no_trust_gate {
            project.config.settings.disable_trust_gate();
        }

        let rows
            = upgrade_interactive::build_rows(Declaration::list(&project, &EcosystemName::ALL.iter().copied().collect())?, |ident| project.try_package_workspace_by_ident(ident).is_some());

        let workspace_names: BTreeMap<_, _> = project.workspaces.iter()
            .map(|workspace| (workspace.manifest_path(), workspace.name.to_file_string()))
            .collect();

        let project_cwd
            = project.project_cwd.to_file_string();

        let project_name = project_cwd
            .rsplit(['/', '\\'])
            .find(|part| !part.is_empty())
            .unwrap_or(&project_cwd)
            .to_string();

        let package_cache
            = project.package_cache()?;

        let install_context = InstallContext::default()
            .with_package_cache(Some(&package_cache))
            .with_project(Some(&project));

        let active_workspace_ident
            = project.active_workspace()?.name.clone();

        let default_range_kind
            = project.config.settings.default_semver_range_prefix.value;

        let fetches: Vec<CellsFuture> = rows.iter()
            .enumerate()
            .map(|(index, row)| {
                let ident
                    = row.ident.clone();
                let range
                    = row.range.clone();

                // The suggestions keep the modifier of the current range
                let options = ResolveOptions {
                    active_workspace_ident: active_workspace_ident.clone(),
                    scope: DependencyScope::default(),
                    range_kind: upgrade_interactive::range_modifier(&ident, &range).unwrap_or(default_range_kind),
                    resolve_tags: true,
                    allow_reuse: false,
                };

                let install_context
                    = &install_context;

                async move {
                    let (range_cell, latest_cell)
                        = upgrade_interactive::fetch_cells(install_context, &options, &ident, &range).await;

                    (index, range_cell, latest_cell)
                }.boxed()
            })
            .collect();

        let model
            = upgrade_interactive::run(Model::new(project_name, rows, workspace_names), fetches).await?;

        if model.outcome != Some(Outcome::Install) {
            return Ok(exit_status_from_code(1));
        }

        let changes
            = model.changes()?;

        if changes.is_empty() {
            return Ok(exit_status_from_code(0));
        }

        let resolutions = model.selected_suggestions().into_iter()
            .map(|(_, suggestion)| suggestion.resolution.clone())
            .collect::<Vec<_>>();

        super::up::install_upgrades(&project, &changes, resolutions, self.mode, self.no_time_gate, self.no_trust_gate).await?;

        Ok(exit_status_from_code(0))
    }
}
