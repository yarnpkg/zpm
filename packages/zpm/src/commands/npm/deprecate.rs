use clipanion::cli;
use serde::Serialize;
use serde_json::Value;
use zpm_primitives::{split_ident_and_selector, Ident};
use zpm_utils::{FromFileString, ToHumanString};

use crate::{
    error::Error,
    project::Project,
    report::{with_report_result, StreamReport, StreamReportConfig},
};

use super::packument::PackumentEditor;

/// Deprecate versions of a package
///
/// This command sets the deprecation message of the published versions of a package that match the given range, or of all its
/// versions if no range is specified. The message is given with `-m,--message`, which is required, and package managers display it
/// when they install a deprecated version. An empty message (`--message ""`) removes the deprecation instead.
///
/// The range applies to prereleases too (`*` matches every version, `1.x` matches `1.2.0-rc.1`), and must match at least one
/// version. Tags aren't supported.
///
/// The request is sent to the registry the package would be published to (the workspace's `publishConfig.registry` if the package is one of
/// the project's workspaces, otherwise `npmPublishRegistry` as configured for its scope or matching package rules) and always requires
/// authentication. If the registry requires two-factor authentication, use `--otp` or enter the code when prompted.
///
/// ## Examples
///
/// Deprecate every version of package `my-pkg`
///
/// `yarn npm deprecate my-pkg --message "This package is no longer maintained"`
///
/// Deprecate the 1.x versions of package `my-pkg`
///
/// `yarn npm deprecate my-pkg@1.x -m "Version 1 is no longer supported, please upgrade"`
///
/// Remove the deprecation of version `1.2.3` of package `my-pkg`
///
/// `yarn npm deprecate my-pkg@1.2.3 --message ""`
///
#[cli::command]
#[cli::path("npm", "deprecate")]
#[cli::category("Npm-related commands")]
pub struct Deprecate {
    /// The deprecation message (an empty message removes the deprecation)
    #[cli::option("-m,--message")]
    message: String,

    /// One-time password to use when the registry requires two-factor authentication
    #[cli::option("--otp")]
    otp: Option<String>,

    /// Print the versions that would be modified without changing anything
    #[cli::option("--dry-run", default = false)]
    dry_run: bool,

    /// Output the result as JSON
    #[cli::option("--json", default = false)]
    json: bool,

    /// The package to deprecate, optionally followed by the range of versions to deprecate (`<name>[@<range>]`)
    package: String,
}

impl Deprecate {
    pub async fn execute(&self) -> Result<(), Error> {
        let (ident, range)
            = parse_package_range(&self.package)?;

        let project
            = Project::new(None).await?;

        let report = StreamReport::new(StreamReportConfig {
            json: self.json,
            ..StreamReportConfig::from_config(&project.config)
        });

        with_report_result(report, async {
            let editor
                = PackumentEditor::new(&project, &ident, self.otp.as_deref()).await?;

            let mut packument
                = editor.fetch().await?;

            let versions
                = packument.versions().into_iter()
                    .filter(|(version, _)| range.as_ref().map_or(true, |range| range.check_ignore_rc(version)))
                    .collect::<Vec<_>>();

            if versions.is_empty() {
                return Err(Error::NpmNoVersionMatchesRange {
                    ident: ident.clone(),
                    range: range.as_ref().map_or_else(|| "*".to_string(), |range| range.source.to_string()),
                });
            }

            // Like npm, the message is set even when it's empty: registries
            // remove the deprecation of the versions whose message is empty.
            if let Some(versions_object) = packument.versions_mut() {
                for (_, key) in &versions {
                    if let Some(Value::Object(manifest)) = versions_object.get_mut(key) {
                        manifest.insert("deprecated".to_string(), Value::String(self.message.clone()));
                    }
                }
            }

            // The packument is sent to the same endpoint as when publishing,
            // as npm does; the revision it contains tells the registry which
            // version of the document it updates.
            if !self.dry_run {
                editor.put(&editor.packument_path(), &packument).await?;
            }

            if self.json {
                #[derive(Serialize)]
                #[serde(rename_all = "camelCase")]
                struct DeprecateOutput<'a> {
                    name: &'a Ident,
                    registry: &'a str,
                    versions: Vec<&'a str>,
                    message: &'a str,
                    dry_run: bool,
                }

                let output = DeprecateOutput {
                    name: &ident,
                    registry: &editor.registry,
                    versions: versions.iter().map(|(_, key)| key.as_str()).collect(),
                    message: &self.message,
                    dry_run: self.dry_run,
                };

                println!("{}", serde_json::to_string(&output).unwrap());
            } else {
                for (version, _) in &versions {
                    let target
                        = format!("version {} of package {}", version.to_print_string(), ident.to_print_string());

                    let message = match (self.message.is_empty(), self.dry_run) {
                        (false, false) => format!("Deprecated {}", target),
                        (false, true) => format!("Would deprecate {}", target),
                        (true, false) => format!("Removed the deprecation of {}", target),
                        (true, true) => format!("Would remove the deprecation of {}", target),
                    };

                    crate::report::if_active_async(|report| {
                        report.info(message);
                    }).await;
                }
            }

            Ok(())
        }).await
    }
}

/// Parses `<name>[@<range>]`; no range, or the `*` range, means every version.
fn parse_package_range(package: &str) -> Result<(Ident, Option<zpm_semver::Range>), Error> {
    let (ident_str, range_str)
        = split_ident_and_selector(package);

    let ident
        = Ident::from_file_string(ident_str)
            .map_err(|_| Error::InvalidIdent(ident_str.to_string()))?;

    let range = match range_str {
        None | Some("") | Some("*") => None,

        Some(range_str) => Some(zpm_semver::Range::from_file_string(range_str)
            .map_err(|_| Error::InvalidRange(range_str.to_string()))?),
    };

    Ok((ident, range))
}
