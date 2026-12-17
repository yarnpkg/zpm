use clipanion::cli;
use serde::Serialize;
use zpm_utils::{DataType, Path, ToFileString, ToHumanString};

use crate::{
    change_report::{
        self,
        github::{self, GithubContext},
        packages::UpdateKind,
        releases::ReleaseDecision,
        ChangeReport, ReportOptions,
    },
    error::Error,
    project::Project,
    report::{with_report_result, StreamReport, StreamReportConfig},
};

/// Generate a report of what the branch changes in the project
///
/// This command compares the project with the commit its branch forked from, and writes a page telling what's hard to read from the diff of a
/// lockfile:
///
/// - The packages that were updated, added, or removed. Updates are sorted by how far the new version is from the previous one (major, minor,
///   patch), and come with the license of the package, its author, and how many times it's downloaded each week. When both versions are small
///   enough, the page also shows how their files differ; otherwise it links to the comparison on the Yarn website.
///
/// - The sources the branch is the first to download packages from: registries, git repositories, and urls of tarballs.
///
/// - The workspaces the branch releases, along with the commands that would record another decision (see `yarn version`).
///
/// The page stands on its own: it doesn't run scripts, and doesn't load anything from the network.
///
/// When the command runs in a GitHub Actions workflow triggered by a pull request, the page is also published as an artifact of the pull request,
/// where reviewers can read it without leaving GitHub. Each run replaces the artifact of the previous one. This requires a token allowed to write
/// to pull requests in the `GITHUB_TOKEN` environment variable; when the page can't be published the command only warns about it, unless
/// `--publish` is set. Branches that have nothing to report don't get an artifact, unless `--publish` is set.
///
/// By default the project is compared with the commit the branch forked from, as found from the base of the pull request or from the
/// `changesetBaseRefs` configuration (the `YARN_CHANGESET_BASE` / `TURBO_SCM_BASE` environment variables are supported too). The history of the
/// repository must be available for this to work: with `actions/checkout`, set `fetch-depth` to `0`.
///
/// Details about the packages are requested from their registries. The names of the packages that come from the public npm registry are also
/// sent to the npm downloads API; the ones from other registries never are.
///
/// ## Examples
///
/// Write the report of the current branch, and open it
///
/// `yarn report --open`
///
/// Write the report of what changed since a given ref to a given file
///
/// `yarn report --since v1.0.0 -o report.html`
///
/// Print the content of the report as JSON
///
/// `yarn report --json`
///
#[cli::command]
#[cli::path("report")]
#[cli::category("Project management")]
pub struct Report {
    /// Compare the project with this ref rather than with the commit the branch forked from
    #[cli::option("--since")]
    since: Option<String>,

    /// Path where the page should be written
    #[cli::option("-o,--output")]
    output: Option<Path>,

    /// Open the page in the browser once it's written
    #[cli::option("--open", default = false)]
    open: bool,

    /// Publish the page as an artifact of the pull request (by default, only when running from a pull request workflow)
    #[cli::option("--publish")]
    publish: Option<bool>,

    /// The name of the pull request artifact
    #[cli::option("--name", default = "yarn-report".to_string())]
    name: String,

    /// Print the content of the report as JSON
    #[cli::option("--json", default = false)]
    json: bool,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct ReportOutput<'a> {
    #[serde(flatten)]
    report: &'a ChangeReport,

    /// Where the page was written
    output: Option<String>,

    /// Where the page was published
    artifact: Option<String>,
}

fn plural(count: usize, singular: &str, plural: &str) -> String {
    match count {
        1 => format!("1 {}", singular),
        _ => format!("{} {}", count, plural),
    }
}

/// What the report found, as a few lines for the terminal.
fn summarize(report: &ChangeReport) -> Vec<String> {
    let mut lines
        = Vec::new();

    let packages
        = &report.packages;

    if !packages.is_empty() {
        let mut parts
            = Vec::new();

        if !packages.updated.is_empty() {
            let kinds = [UpdateKind::Major, UpdateKind::Downgrade, UpdateKind::Minor, UpdateKind::Patch, UpdateKind::Prerelease, UpdateKind::Changed]
                .into_iter()
                .map(|kind| (kind, packages.updated.iter().filter(|update| update.kind == kind).count()))
                .filter(|(_, count)| *count > 0)
                .map(|(kind, count)| format!("{} {}", count, kind.label()))
                .collect::<Vec<_>>();

            parts.push(format!("{} updated ({})", packages.updated.len(), kinds.join(", ")));
        }

        if !packages.added.is_empty() {
            parts.push(format!("{} added", packages.added.len()));
        }

        if !packages.removed.is_empty() {
            parts.push(format!("{} removed", packages.removed.len()));
        }

        lines.push(format!("Packages: {}", parts.join(", ")));
    }

    for source in &report.sources.added {
        lines.push(format!(
            "New source: {} ({}, serves {})",
            DataType::Url.colorize(&source.source.location),
            source.source.kind.label(),
            plural(source.package_count, "package", "packages"),
        ));
    }

    let releases
        = &report.releases;

    if !releases.workspaces.is_empty() {
        let mut parts
            = Vec::new();

        let released
            = releases.count(ReleaseDecision::Release) + releases.count(ReleaseDecision::Bumped);

        if released > 0 {
            parts.push(format!("{} to release", released));
        }

        for (decision, label) in [(ReleaseDecision::Undecided, "undecided"), (ReleaseDecision::Declined, "declined")] {
            let count
                = releases.count(decision);

            if count > 0 {
                parts.push(format!("{} {}", count, label));
            }
        }

        lines.push(format!("Workspaces: {}", parts.join(", ")));
    }

    if lines.is_empty() {
        lines.push("The branch doesn't change the packages of the project, and doesn't release any workspace".to_string());
    }

    lines
}

impl Report {
    pub async fn execute(&self) -> Result<(), Error> {
        let project
            = Project::new(None).await?;

        let report = StreamReport::new(StreamReportConfig {
            json: self.json,
            ..StreamReportConfig::from_config(&project.config)
        });

        with_report_result(report, async {
            let github_context
                = GithubContext::from_env();

            let change_report = change_report::generate(&project, &ReportOptions {
                since: self.since.clone(),
                github: github_context.clone(),
                fetch_details: true,
            }).await?;

            let html
                = change_report::html::render(&change_report);

            let pull_request
                = github_context.as_ref()
                    .and_then(|context| context.pull_request.as_ref());

            // Unless we're told otherwise, publishing is a courtesy: we don't
            // attach empty reports to every pull request, and a workflow that
            // isn't allowed to publish (the ones of forks aren't) still passes
            let should_publish = match self.publish {
                Some(publish) => publish,
                None => pull_request.is_some() && !change_report.is_empty(),
            };

            let is_publish_required
                = self.publish == Some(true);

            let mut artifact
                = None;
            let mut publish_error
                = None;

            if should_publish {
                let (Some(github_context), Some(pull_request)) = (github_context.as_ref(), pull_request) else {
                    return Err(Error::GithubPullRequestNotFound);
                };

                match github::publish_artifact(&project.http_client, github_context, pull_request, &self.name, &html).await {
                    Ok(published) => {
                        artifact = Some(published);
                    },

                    Err(error) if is_publish_required => {
                        return Err(error);
                    },

                    Err(error) => {
                        publish_error = Some(error);
                    },
                }
            }

            // The page is only worth a file of its own when nobody could
            // read it otherwise
            let needs_temp_file
                = self.open || (!self.json && artifact.is_none());

            let output_path = match &self.output {
                Some(output) => Some(Path::current_dir()?.with_join(output)),
                None if needs_temp_file => Some(Path::temp_dir_pattern("yarn-report-<>")?.with_join_str("report.html")),
                None => None,
            };

            if let Some(output_path) = &output_path {
                output_path
                    .fs_create_parent()?
                    .fs_write_text(&html)?;
            }

            if self.json {
                let output = ReportOutput {
                    report: &change_report,
                    output: output_path.as_ref().map(|path| path.to_file_string()),
                    artifact: artifact.as_ref().map(|artifact| artifact.url.clone()),
                };

                println!("{}", serde_json::to_string(&output).map_err(|error| Error::SerializationError(error.to_string()))?);
            }

            crate::report::if_active_async(|report| {
                if !self.json {
                    report.info(format!("Comparing the project with {}", DataType::Code.colorize(&change_report.project.base[..change_report.project.base.len().min(7)])));

                    for line in summarize(&change_report) {
                        report.info(line);
                    }

                    for note in &change_report.notes {
                        report.warn(note.clone());
                    }

                    if let Some(output_path) = &output_path {
                        report.info(format!("Report written to {}", output_path.to_print_string()));
                    }

                    if let Some(artifact) = &artifact {
                        let verb = match artifact.created {
                            true => "published",
                            false => "updated",
                        };

                        report.info(format!("Report {} on the pull request: {}", verb, DataType::Url.colorize(&artifact.url)));
                    }
                }

                if let Some(error) = &publish_error {
                    report.warn(format!("The report couldn't be published on the pull request: {}", error));
                }
            }).await;

            if self.open {
                if let Some(output_path) = &output_path {
                    open::that(output_path.to_path_buf())?;
                }
            }

            Ok(())
        }).await
    }
}
