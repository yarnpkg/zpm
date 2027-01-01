use serde::Serialize;
use zpm_primitives::EcosystemName;
use zpm_utils::{tree, DataType, Path, ToFileString, ToHumanString};

use crate::{
    change_report::{
        self,
        github::{self, GithubContext, PublishedArtifact},
        packages::{ecosystem_label, UpdateKind},
        releases::ReleaseDecision,
        ChangeReport, ExportFormat, ReportOptions,
    },
    error::Error,
    project::Project,
    report::{with_report_result, StreamReport, StreamReportConfig},
};

use super::Info;

/// The name of the artifact the report is published as; each run replaces
/// the one of the previous run.
const ARTIFACT_NAME: &str = "yarn-report";

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct ReportOutput<'a> {
    #[serde(flatten)]
    report: &'a ChangeReport,

    /// Where the report was exported
    export_path: Option<String>,

    /// Where the report was published
    artifact: Option<String>,
}

fn plural(count: usize, singular: &str, plural: &str) -> String {
    match count {
        1 => format!("1 {}", singular),
        _ => format!("{} {}", count, plural),
    }
}

fn line<'a>(text: String) -> tree::Node<'a> {
    tree::Node {
        label: Some(text),
        value: None,
        children: None,
    }
}

fn section<'a>(title: String, children: Vec<tree::Node<'a>>) -> tree::Node<'a> {
    tree::Node {
        label: Some(title),
        value: None,
        children: Some(tree::TreeNodeChildren::Vec(children)),
    }
}

fn colorize_name(name: &str, ecosystem: EcosystemName) -> String {
    match ecosystem_label(ecosystem) {
        Some(label) => format!("{} ({})", DataType::Ident.colorize(name), label),
        None => DataType::Ident.colorize(name),
    }
}

fn colorize_kind(kind: UpdateKind) -> String {
    let data_type = match kind {
        UpdateKind::Major | UpdateKind::Downgrade => DataType::Error,
        UpdateKind::Minor => DataType::Warning,
        UpdateKind::Patch | UpdateKind::Prerelease => DataType::Success,
        UpdateKind::Changed => DataType::Info,
    };

    data_type.colorize(kind.label())
}

/// What the report found, as a tree for the terminal.
fn render_tree<'a>(report: &ChangeReport, export_path: Option<&Path>, artifact: Option<&PublishedArtifact>) -> tree::Node<'a> {
    let mut children = vec![
        line(format!("Comparing the project with {}", DataType::Code.colorize(&report.project.base[..report.project.base.len().min(7)]))),
    ];

    // The changes that deserve the most attention come first, as on the page
    if !report.settings.is_empty() {
        let value = |value: &Option<String>| match value {
            Some(value) => DataType::Code.colorize(value),
            None => DataType::Null.colorize("unset"),
        };

        children.push(section(format!("Configuration ({})", report.settings.len()), report.settings.iter().map(|setting| {
            line(format!("{}: {} → {}", DataType::Code.colorize(&setting.name), value(&setting.from), value(&setting.to)))
        }).collect()));
    }

    if !report.sources.added.is_empty() {
        children.push(section(format!("New sources ({})", report.sources.added.len()), report.sources.added.iter().map(|source| {
            line(format!(
                "{} ({}, serves {})",
                DataType::Url.colorize(&source.source.location),
                source.source.kind.label(),
                plural(source.package_count, "package", "packages"),
            ))
        }).collect()));
    }

    let packages
        = &report.packages;

    if !packages.added.is_empty() {
        children.push(section(format!("Added packages ({})", packages.added.len()), packages.added.iter().map(|addition| {
            line(format!("{}: {}", colorize_name(&addition.name, addition.ecosystem), DataType::Reference.colorize(&addition.locked.version)))
        }).collect()));
    }

    let update_sections: [(&str, &[UpdateKind]); 5] = [
        ("Downgrades", &[UpdateKind::Downgrade]),
        ("Major upgrades", &[UpdateKind::Major]),
        ("Minor upgrades", &[UpdateKind::Minor]),
        ("Patch upgrades", &[UpdateKind::Patch]),
        ("Other updates", &[UpdateKind::Prerelease, UpdateKind::Changed]),
    ];

    for (title, kinds) in update_sections {
        let updates = packages.updated.iter()
            .filter(|update| kinds.contains(&update.kind))
            .collect::<Vec<_>>();

        if updates.is_empty() {
            continue;
        }

        children.push(section(format!("{} ({})", title, updates.len()), updates.into_iter().map(|update| {
            line(format!(
                "{}: {} → {} ({})",
                colorize_name(&update.name, update.ecosystem),
                DataType::Reference.colorize(&update.from.version),
                DataType::Reference.colorize(&update.to.version),
                colorize_kind(update.kind),
            ))
        }).collect()));
    }

    if !packages.removed.is_empty() {
        children.push(section(format!("Removed packages ({})", packages.removed.len()), packages.removed.iter().map(|removal| {
            line(format!("{}: {}", colorize_name(&removal.name, removal.ecosystem), DataType::Reference.colorize(&removal.version)))
        }).collect()));
    }

    if !report.releases.workspaces.is_empty() {
        children.push(section(format!("Workspaces ({})", report.releases.workspaces.len()), report.releases.workspaces.iter().map(|workspace| {
            let decision = match workspace.decision {
                ReleaseDecision::Release | ReleaseDecision::Bumped => match (&workspace.previous_version, &workspace.next_version) {
                    (Some(previous), Some(next)) => format!("{} → {}", DataType::Reference.colorize(previous), DataType::Reference.colorize(next)),
                    (None, Some(next)) => format!("released as {}", DataType::Reference.colorize(next)),
                    (_, None) => "released".to_string(),
                },

                ReleaseDecision::Undecided => DataType::Warning.colorize("undecided"),
                ReleaseDecision::Declined => "declined".to_string(),
            };

            line(format!("{}: {}", DataType::Ident.colorize(&workspace.name), decision))
        }).collect()));
    }

    if report.is_empty() {
        children.push(line("The branch doesn't change the packages of the project, nor its configuration, and doesn't release any workspace".to_string()));
    }

    if let Some(export_path) = export_path {
        children.push(line(format!("Report exported to {}", export_path.to_print_string())));
    }

    if let Some(artifact) = artifact {
        let verb = match artifact.created {
            true => "published",
            false => "updated",
        };

        children.push(line(format!("Report {} on the pull request: {}", verb, DataType::Url.colorize(&artifact.url))));
    }

    tree::Node {
        label: None,
        value: None,
        children: Some(tree::TreeNodeChildren::Vec(children)),
    }
}

impl Info {
    pub(super) async fn execute_report(&self) -> Result<(), Error> {
        // The report always describes the whole project
        let incompatible_options = [
            ("-A,--all", self.all),
            ("-R,--recursive", self.recursive),
            ("-X,--extra", !self.extra.is_empty()),
            ("--cache", self.cache),
            ("--dependents", self.dependents),
            ("--manifest", self.manifest),
            ("--name-only", self.name_only),
            ("--virtuals", self.virtuals),
            ("--sbom", self.sbom),
            ("--format", self.format.is_some()),
        ];

        for (name, is_set) in incompatible_options {
            if is_set {
                return Err(Error::ConflictingOptions(format!("--report can't be combined with {}", name)));
            }
        }

        if !self.patterns.is_empty() {
            return Err(Error::ConflictingOptions("--report can't be combined with package patterns; it always describes the whole project".to_string()));
        }

        if self.export_path.is_some() && self.export.is_none() && !self.open {
            return Err(Error::ConflictingOptions("--export-path requires --export".to_string()));
        }

        // Opening the report only makes sense for the page
        let export = match self.open {
            true => Some(self.export.unwrap_or(ExportFormat::Html)),
            false => self.export,
        };

        let project
            = Project::new(None).await?;

        let report = StreamReport::new(StreamReportConfig {
            json: self.json,
            ..StreamReportConfig::from_config(&project.config)
        });

        let (change_report, export_path, artifact) = with_report_result(report, async {
            let github_context
                = GithubContext::from_env();

            let change_report = change_report::generate(&project, &ReportOptions {
                since: self.since.clone(),
                github: github_context.clone(),
                fetch_details: true,
            }).await?;

            let pull_request
                = github_context.as_ref()
                    .and_then(|context| context.pull_request.as_ref());

            // Unless we're told otherwise, we don't attach empty reports to
            // every pull request
            let should_publish = match self.publish {
                Some(publish) => publish,
                None => pull_request.is_some() && !change_report.is_empty(),
            };

            let is_publish_required
                = self.publish == Some(true);

            let publish_to = match (should_publish, &github_context, pull_request) {
                (false, _, _) => None,
                (true, Some(github_context), Some(pull_request)) => Some((github_context, pull_request)),
                (true, _, _) => return Err(Error::GithubPullRequestNotFound),
            };

            let html = match export.is_some() || publish_to.is_some() {
                true => Some(change_report::html::render(&change_report)),
                false => None,
            };

            let mut artifact
                = None;

            if let (Some((github_context, pull_request)), Some(html)) = (publish_to, &html) {
                // Unless it's required, publishing is a courtesy: a workflow
                // that isn't allowed to publish (the ones of forks aren't)
                // still passes
                match github::publish_artifact(&project.http_client, github_context, pull_request, ARTIFACT_NAME, html).await {
                    Ok(published) => {
                        artifact = Some(published);
                    },

                    Err(error) if is_publish_required => {
                        return Err(error);
                    },

                    Err(error) => {
                        crate::report::if_active_async(|report| {
                            report.warn(format!("The report couldn't be published on the pull request: {}", error));
                        }).await;
                    },
                }
            }

            let export_path = match (export, &html) {
                (Some(ExportFormat::Html), Some(html)) => {
                    let export_path = match &self.export_path {
                        Some(export_path) => Path::current_dir()?.with_join(export_path),
                        None => Path::temp_dir_pattern("yarn-report-<>")?.with_join_str("report.html"),
                    };

                    export_path
                        .fs_create_parent()?
                        .fs_write_text(html)?;

                    Some(export_path)
                },

                _ => None,
            };

            crate::report::if_active_async(|report| {
                for note in &change_report.notes {
                    report.warn(note.clone());
                }
            }).await;

            Ok((change_report, export_path, artifact))
        }).await?;

        if self.json {
            let output = ReportOutput {
                report: &change_report,
                export_path: export_path.as_ref().map(|path| path.to_file_string()),
                artifact: artifact.as_ref().map(|artifact| artifact.url.clone()),
            };

            println!("{}", serde_json::to_string(&output).map_err(|error| Error::SerializationError(error.to_string()))?);
        } else {
            let root_node
                = render_tree(&change_report, export_path.as_ref(), artifact.as_ref());

            print!("{}", tree::TreeRenderer::new().render_text(&root_node));
        }

        if self.open {
            if let Some(export_path) = &export_path {
                open::that(export_path.to_path_buf())?;
            }
        }

        Ok(())
    }
}
