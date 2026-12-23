use clipanion::cli;
use zpm_config::Source;
use zpm_parsers::JsonDocument;
use zpm_utils::{DataType, Path, ToHumanString, is_terminal};

use crate::{error::Error, immutable, project::{self, InstallCheck, InstallMode, InstallRequest, RunInstallOptions}, report::{self, StreamReport, StreamReportConfig, with_report_result}};

/// Install dependencies
///
/// This command resolves, fetches, links, and builds the dependencies for the current project.
///
/// - **Resolution:** Yarn selects concrete package versions that satisfy the dependency ranges declared by your workspaces.
///
/// - **Fetch:** Yarn downloads missing packages and stores them in the cache configured by `cacheFolder`.
///
/// - **Link:** Yarn writes the dependency tree to disk using the configured linker, such as Plug'n'Play or `node_modules`.
///
/// - **Build:** Yarn runs required build scripts in dependency order, subject to `enableScripts` and package trust rules.
///
/// Projects using zero-installs may not need to run this command after every clone or branch switch, provided the cache and install artifacts are
/// checked into the repository.
///
/// If `--immutable` is set, Yarn aborts if the lockfile or any configured immutable pattern would be modified. `--frozen-lockfile` is accepted as
/// an alias for compatibility. This is enabled by default in CI environments (pass `--no-immutable` to opt out). The lockfile is checked before
/// the link step, so an install that would have modified it leaves the install artifacts untouched (the packages it had to fetch to compute the
/// new lockfile stay in the cache).
///
/// If the `--immutable-cache` option is set, Yarn will abort with an error exit code if the cache folder was to be modified (either because files would be added, or because they'd be removed).
///
/// Installs also sort the dependency fields of the workspaces' `package.json` files alphabetically. Under `--immutable` they don't modify them:
/// once the lockfile is checked, and before the link step, the install fails and lists the manifests and fields to sort, which running
/// `yarn install` without `--immutable` does.
///
/// If `--refresh-lockfile` is set, Yarn keeps the same resolutions but refreshes their metadata. Combined with `--immutable`, it validates that the
/// lockfile metadata is still consistent. Hardened mode enables this behavior automatically in public pull-request contexts.
///
/// If `--check-cache` is set, Yarn refetches packages and verifies that the remote checksum matches both the lockfile and any existing cache entry.
/// This is useful for zero-install projects that accept third-party pull requests.
///
/// If the `--inline-builds` option is set, Yarn will verbosely print the output of the build steps of your dependencies (instead of writing them into individual files). This is likely useful mostly for debug purposes only when using Docker-like environments.
///
/// If the `--mode=<mode>` option is set, Yarn will change which artifacts are generated. The modes currently supported are:
///
/// - `skip-build` will not run the build scripts at all. Note that this is different from setting `enableScripts` to false because the latter will disable build scripts, and thus affect the content of the artifacts generated on disk, whereas the former will just disable the build step - but not the scripts themselves, which just won't run.
///
/// - `update-lockfile` will skip the link step altogether, and only fetch packages that are missing from the lockfile (or that have no associated checksums). This mode is typically used by tools like Renovate or Dependabot to keep a lockfile up-to-date without incurring the full install cost.
///
/// ## Examples
///
/// Install the project
///
/// `yarn install`
///
/// Validate a project when using Zero-Installs
///
/// `yarn install --immutable --immutable-cache`
///
/// Validate a project when using Zero-Installs (slightly safer if you accept external PRs)
///
/// `yarn install --immutable --immutable-cache --check-cache`
///
/// Update the lockfile without linking the packages
///
/// `yarn install --mode=update-lockfile`
///
/// Download the lazy packages, for example to prepare a CI image or to work offline
///
/// `yarn install --fetch-lazy`
///
#[cli::command(default)]
#[cli::path("install")]
#[cli::category("Dependency management")]
pub struct Install {
    /// Validate that lockfile resolutions are coherent
    #[cli::option("--check-resolutions", default = false)]
    check_resolutions: bool,

    /// Abort if the lockfile or immutable patterns would be modified
    #[cli::option("--immutable,--frozen-lockfile")]
    immutable: Option<bool>,

    /// Abort if the cache folder would be modified
    #[cli::option("--immutable-cache")]
    immutable_cache: Option<bool>,

    /// Refetch packages and verify their checksums against the lockfile and cache
    #[cli::option("--check-checksums,--check-cache", default = false)]
    check_checksums: bool,

    /// Refresh package metadata stored in the lockfile
    #[cli::option("--refresh-lockfile", default = false)]
    refresh_lockfile: bool,

    /// Run a full install even when everything looks up-to-date; defaults to true in interactive terminals
    #[cli::option("-f,--force", default = is_terminal())]
    force: bool,

    /// Select which install artifacts Yarn should generate
    #[cli::option("--mode")]
    mode: Option<InstallMode>,

    /// Hide any output but errors
    #[cli::option("--silent", default = false)]
    silent: bool,

    /// Verbosely print the output of the build steps of your dependencies
    #[cli::option("--inline-builds", default = false)]
    inline_builds: bool,

    /// Format the output as an NDJSON stream
    #[cli::option("--json", default = false)]
    json: bool,

    /// Also download the lazy packages (`dependenciesMeta.<name>.lazy`), which are otherwise only downloaded when their binaries are called
    #[cli::option("--fetch-lazy", default = false)]
    fetch_lazy: bool,
}

impl Install {
    pub async fn execute(&self) -> Result<(), Error> {
        let mut project
            = project::Project::new(None).await?;

        if !project.package_cwd.is_empty() {
            let cwd_manifest_path = project
                .project_cwd
                .with_join(&project.package_cwd)
                .with_join_str(project::MANIFEST_NAME);

            if cwd_manifest_path.fs_exists() && project.try_workspace_by_rel_path(&project.package_cwd)?.is_none() {
                let nearest = project
                    .project_cwd
                    .with_join(&project.package_cwd);

                return Err(Error::PackageDirectoryNotInProject {
                    nearest_path: nearest,
                    project_path: project.project_cwd.clone(),
                });
            }
        }

        if self.mode == Some(InstallMode::UpdateLockfile) && (self.immutable == Some(true) || self.immutable_cache == Some(true)) {
            return Err(Error::ImmutableWithUpdateLockfile);
        }

        // Honour both `--immutable` and `--no-immutable` so users can
        // opt out of the CI or hardened-mode default.
        match self.immutable {
            Some(value) => project.config.settings.enable_immutable_installs.force(value, Source::Cli),
            None => {},
        }

        if self.mode == Some(InstallMode::UpdateLockfile) {
            project.config.settings.enable_immutable_installs.force(false, Source::Cli);
        }

        if self.immutable_cache == Some(true) {
            project.config.settings.enable_immutable_cache.force(true, Source::Cli);
        }

        let refresh_lockfile = self.refresh_lockfile
            || project.config.settings.enable_hardened_mode.value;

        // Held until the end, so that we don't check whether the project is
        // up-to-date (or sort its manifests) while another command installs it
        let (_install_lock, _)
            = project.acquire_install_lock().await?;

        let unsorted_manifests
            = find_unsorted_manifests(&project)?;

        // A plain `yarn install` can stop right away when the previous
        // install is provably still current. Interactive runs skip this
        // fast path so that a manually damaged project (say, a deleted
        // package folder) heals when the user reaches for `yarn install`.
        let can_skip_install = !self.force
            && !self.check_resolutions
            && !self.check_checksums
            && !refresh_lockfile
            && self.mode.is_none()
            // Installs other than this one (lazy installs, `yarn dedupe`, ...)
            // don't sort the manifests, so the project they leave behind can
            // be up-to-date and still have some to sort
            && unsorted_manifests.is_empty();

        // An explicit install is the one that brings everything up to date:
        // every workspace, their devDependencies, and whatever the previous
        // installs left to do.
        let request = InstallRequest {
            workspaces: None,
            dev_dependencies: true,
            complete: true,
        };

        let is_up_to_date = can_skip_install && {
            project.refresh_install_state()?;
            project.check_install(&request)? == InstallCheck::Satisfied
        };

        if is_up_to_date {
            let report = StreamReport::new(StreamReportConfig {
                include_version: true,
                json: self.json,
                silent_or_error: self.silent,
                ..StreamReportConfig::from_config(&project.config)
            });

            with_report_result(report, async {
                report::if_active(|report| {
                    report.info(format!("All dependencies are up-to-date, nothing to do. Run with {} to ignore this check.", DataType::Code.colorize("--force")));
                });

                Ok(())
            }).await?;

            return Ok(());
        }

        // Installs sort the dependencies of the manifests, which immutable
        // installs can't do. They fail instead, but only once the lockfile
        // was checked: when it's out of sync as well (say, after adding a
        // dependency by hand), that's what we want to report, and fixing it
        // fixes the manifests too.
        let refused_manifest_changes = if project.config.settings.enable_immutable_installs.value {
            (!unsorted_manifests.is_empty())
                .then(|| describe_unsorted_manifests(&unsorted_manifests))
        } else {
            for manifest in &unsorted_manifests {
                project.project_cwd
                    .with_join(&manifest.rel_path)
                    .fs_change(&manifest.sorted_content, false)?;
            }

            None
        };

        // Snapshot each `immutablePatterns` glob so we can fail loudly
        // if --immutable later changes a pinned path.
        let immutable_patterns: Vec<_> = project.config.settings.immutable_patterns
            .iter()
            .map(|setting| setting.value.clone())
            .collect();
        let pattern_check_enabled = project.config.settings.enable_immutable_installs.value
            && !immutable_patterns.is_empty();
        let pre_snapshot = if pattern_check_enabled {
            Some(immutable_patterns
                .iter()
                .map(|pattern| -> Result<_, Error> {
                    Ok((pattern.raw().to_string(), immutable::snapshot_pattern(&project.project_cwd, pattern)?))
                })
                .collect::<Result<Vec<_>, Error>>()?)
        } else {
            None
        };

        project.run_install(RunInstallOptions {
            check_checksums: self.check_checksums,
            check_resolutions: self.check_resolutions,
            refresh_lockfile,
            mode: self.mode,
            silent_or_error: self.silent,
            json: self.json,
            inline_builds: self.inline_builds,
            // The lazy packages aren't part of what makes an install
            // up-to-date, so we can't skip it when asked to download them
            force: self.force || self.fetch_lazy,
            refused_manifest_changes,
            fetch_lazy: match self.fetch_lazy {
                true => crate::lazy::FetchLazy::All,
                false => crate::lazy::FetchLazy::None,
            },
            ..Default::default()
        }).await?;

        if let Some(pre_snapshot) = pre_snapshot {
            for (pattern_raw, pre_hash) in pre_snapshot {
                let glob = immutable_patterns
                    .iter()
                    .find(|p| p.raw() == pattern_raw)
                    .expect("immutable pattern vanished mid-install");
                let post_hash = immutable::snapshot_pattern(&project.project_cwd, glob)?;
                if post_hash != pre_hash {
                    return Err(Error::ImmutablePatternViolation(pattern_raw));
                }
            }
        }

        Ok(())
    }
}

/// A workspace manifest whose dependencies aren't sorted alphabetically.
struct UnsortedManifest {
    /// Location of the manifest, relative to the project.
    rel_path: Path,

    /// The dependency fields that aren't sorted.
    fields: Vec<&'static str>,

    /// The content of the manifest once they are.
    sorted_content: Vec<u8>,
}

/// Finds the workspace manifests whose dependency fields aren't sorted
/// alphabetically. Installs sort them, like Yarn Berry does, so that the
/// manifests don't depend on who (or which tool) edited them last.
fn find_unsorted_manifests(project: &project::Project) -> Result<Vec<UnsortedManifest>, Error> {
    const DEPENDENCY_FIELDS: &[&str] = &[
        "dependencies",
        "devDependencies",
        "optionalDependencies",
        "peerDependencies",
    ];

    let mut unsorted_manifests
        = Vec::new();

    for workspace in project.package_json_workspaces() {
        let manifest_content = workspace.manifest_path()
            .fs_read_prealloc()?;

        let mut document
            = JsonDocument::new(manifest_content)?;

        let mut unsorted_fields
            = Vec::new();

        for field_name in DEPENDENCY_FIELDS {
            let field_path
                = zpm_parsers::Path::from_segments(vec![field_name.to_string()]);

            if document.sort_object_keys(&field_path)? {
                unsorted_fields.push(*field_name);
            }
        }

        if !unsorted_fields.is_empty() {
            unsorted_manifests.push(UnsortedManifest {
                rel_path: workspace.rel_path.with_join_str(project::MANIFEST_NAME),
                fields: unsorted_fields,
                sorted_content: document.input,
            });
        }
    }

    Ok(unsorted_manifests)
}

/// Lists the manifests and their unsorted fields, for instance
/// `package.json (dependencies), packages/foo/package.json (dependencies, devDependencies)`.
fn describe_unsorted_manifests(unsorted_manifests: &[UnsortedManifest]) -> String {
    unsorted_manifests.iter()
        .map(|manifest| format!("{} ({})", manifest.rel_path.to_print_string(), manifest.fields.join(", ")))
        .collect::<Vec<_>>()
        .join(", ")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn describe_unsorted_manifests_lists_each_manifest_with_its_fields() {
        let unsorted_manifests = vec![
            UnsortedManifest {
                rel_path: Path::try_from("package.json").unwrap(),
                fields: vec!["dependencies"],
                sorted_content: vec![],
            },
            UnsortedManifest {
                rel_path: Path::try_from("packages/foo/package.json").unwrap(),
                fields: vec!["dependencies", "peerDependencies"],
                sorted_content: vec![],
            },
        ];

        // The paths may be colorized
        let description
            = describe_unsorted_manifests(&unsorted_manifests);

        let (root, foo)
            = description.split_once(" (dependencies), ").unwrap();

        assert!(root.contains("package.json"));
        assert!(!root.contains("packages/foo"));

        assert!(foo.contains("packages/foo/package.json"));
        assert!(foo.ends_with(" (dependencies, peerDependencies)"));
    }
}
