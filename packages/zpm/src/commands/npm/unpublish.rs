use clipanion::cli;
use serde::Serialize;
use serde_json::{Map, Value};
use zpm_primitives::{split_ident_and_selector, Ident};
use zpm_semver::Version;
use zpm_utils::{DataType, FromFileString, ToFileString, ToHumanString};

use crate::{
    error::Error,
    project::{Project, MANIFEST_NAME},
    report::{with_report_result, StreamReport, StreamReportConfig},
};

use super::packument::{Packument, PackumentEditor};

/// Remove a version of a package, or a whole package, from the npm registry
///
/// This command unpublishes a version of a package from the registry. If no package is specified, Yarn will default to the version of
/// the current workspace (as set in its `name` and `version` fields).
///
/// The dist-tags pointing to the unpublished version are removed, except `latest`, which moves to the highest remaining version.
///
/// To unpublish a whole package, specify its name without a version (or with `*` as version) and set `--force`. Unpublishing the last
/// remaining version of a package unpublishes the whole package, which requires `--force` too. Note that the npm registry only lets
/// packages be unpublished under some conditions, that an unpublished version can never be published again, and that no new version of
/// a package unpublished entirely can be published for 24 hours: deprecating versions (`yarn npm deprecate`) is often a better option.
///
/// The requests are sent to the registry the package would be published to (the workspace's `publishConfig.registry` if the package is one
/// of the project's workspaces, otherwise `npmPublishRegistry` as configured for its scope or matching package rules) and always require
/// authentication. If the registry requires two-factor authentication, use `--otp` or enter the code when prompted.
///
/// ## Examples
///
/// Unpublish version `1.2.3` of package `my-pkg`
///
/// `yarn npm unpublish my-pkg@1.2.3`
///
/// Unpublish the version of the current workspace
///
/// `yarn npm unpublish`
///
/// Unpublish every version of package `my-pkg`
///
/// `yarn npm unpublish my-pkg --force`
///
#[cli::command]
#[cli::path("npm", "unpublish")]
#[cli::category("Npm-related commands")]
pub struct Unpublish {
    /// Allow unpublishing a whole package, or its last remaining version
    #[cli::option("-f,--force", default = false)]
    force: bool,

    /// One-time password to use when the registry requires two-factor authentication
    #[cli::option("--otp")]
    otp: Option<String>,

    /// Print what would be unpublished without changing anything
    #[cli::option("--dry-run", default = false)]
    dry_run: bool,

    /// Output the result as JSON
    #[cli::option("--json", default = false)]
    json: bool,

    /// The package to unpublish, optionally followed by the version to unpublish (`<name>[@<version>]`; defaults to the current workspace)
    package: Option<String>,
}

/// The changes made to the dist-tags when unpublishing a version.
struct DistTagChanges {
    removed: Vec<String>,
    latest: Option<String>,
}

impl Unpublish {
    pub async fn execute(&self) -> Result<(), Error> {
        let project
            = Project::new(None).await?;

        let report = StreamReport::new(StreamReportConfig {
            json: self.json,
            ..StreamReportConfig::from_config(&project.config)
        });

        with_report_result(report, async {
            self.execute_with_project(&project).await
        }).await
    }

    async fn execute_with_project(&self, project: &Project) -> Result<(), Error> {
        let (ident, version)
            = self.target(project)?;

        if version.is_none() && !self.force {
            return Err(Error::CannotUnpublishWholeNpmPackage(ident));
        }

        let editor
            = PackumentEditor::new(project, &ident, self.otp.as_deref()).await?;

        let mut packument
            = editor.fetch().await?;

        let version_key = match &version {
            Some(version) => {
                let key = packument.versions().into_iter()
                    .find(|(candidate, _)| candidate == version)
                    .map(|(_, key)| key)
                    .ok_or_else(|| Error::NpmVersionNotPublished {ident: ident.clone(), version: version.clone()})?;

                Some(key)
            },

            None => {
                None
            },
        };

        let version_keys
            = packument.version_keys();

        // Like libnpmpublish, unpublishing the only version of a package
        // unpublishes the whole package.
        let version_key = match version_key {
            Some(_) if version_keys.len() == 1 && !self.force => {
                return Err(Error::CannotUnpublishLastNpmVersion {ident: ident.clone(), version: version.clone().unwrap()});
            },

            Some(_) if version_keys.len() == 1 => {
                None
            },

            version_key => {
                version_key
            },
        };

        let (versions, dist_tag_changes) = match &version_key {
            Some(version_key) => {
                let dist_tag_changes
                    = self.unpublish_version(&editor, &ident, &mut packument, version_key).await?;

                (vec![version_key.clone()], Some(dist_tag_changes))
            },

            None => {
                if !self.dry_run {
                    let rev
                        = packument.rev(&ident)?;

                    editor.delete(&editor.revision_path(&rev)).await?;
                }

                (version_keys, None)
            },
        };

        if self.json {
            #[derive(Serialize)]
            #[serde(rename_all = "camelCase")]
            struct UnpublishOutput<'a> {
                name: &'a Ident,
                registry: &'a str,
                versions: &'a [String],
                whole_package: bool,
                #[serde(skip_serializing_if = "Option::is_none")]
                dist_tags: Option<&'a Value>,
                dry_run: bool,
            }

            let output = UnpublishOutput {
                name: &ident,
                registry: &editor.registry,
                versions: &versions,
                whole_package: dist_tag_changes.is_none(),
                dist_tags: dist_tag_changes.as_ref().and_then(|_| packument.document.get("dist-tags")),
                dry_run: self.dry_run,
            };

            println!("{}", serde_json::to_string(&output).unwrap());
            return Ok(());
        }

        let pretty_ident
            = ident.to_print_string();

        let mut messages
            = Vec::new();

        match &dist_tag_changes {
            Some(dist_tag_changes) => {
                let pretty_version
                    = DataType::Range.colorize(&versions[0]);

                messages.push(match self.dry_run {
                    false => format!("Unpublished version {} of package {}", pretty_version, pretty_ident),
                    true => format!("Would unpublish version {} of package {}", pretty_version, pretty_ident),
                });

                for tag in &dist_tag_changes.removed {
                    let pretty_tag
                        = DataType::Code.colorize(tag);

                    messages.push(match self.dry_run {
                        false => format!("Tag {} removed from package {}", pretty_tag, pretty_ident),
                        true => format!("Tag {} would be removed from package {}", pretty_tag, pretty_ident),
                    });
                }

                if let Some(latest) = &dist_tag_changes.latest {
                    let pretty_tag
                        = DataType::Code.colorize("latest");
                    let pretty_latest
                        = DataType::Range.colorize(latest);

                    messages.push(match self.dry_run {
                        false => format!("Tag {} moved to version {} of package {}", pretty_tag, pretty_latest, pretty_ident),
                        true => format!("Tag {} would move to version {} of package {}", pretty_tag, pretty_latest, pretty_ident),
                    });
                }
            },

            None => {
                let version_count = match versions.len() {
                    1 => "1 version".to_string(),
                    count => format!("{} versions", count),
                };

                messages.push(match self.dry_run {
                    false => format!("Unpublished package {} ({})", pretty_ident, version_count),
                    true => format!("Would unpublish package {} ({})", pretty_ident, version_count),
                });
            },
        }

        crate::report::if_active_async(|report| {
            for message in messages {
                report.info(message);
            }
        }).await;

        Ok(())
    }

    /// Returns the package to unpublish, and the version to unpublish (`None`
    /// to unpublish the whole package).
    fn target(&self, project: &Project) -> Result<(Ident, Option<Version>), Error> {
        let Some(package) = &self.package else {
            let workspace
                = project.active_workspace()?;

            let manifest
                = workspace.required_package_json()?;

            let ident
                = manifest.name.clone()
                    .ok_or_else(|| Error::MissingWorkspaceName(workspace.path.with_join_str(MANIFEST_NAME)))?;

            return Ok((ident, manifest.remote.version.clone()));
        };

        let (ident_str, selector)
            = split_ident_and_selector(package);

        let ident
            = Ident::from_file_string(ident_str)
                .map_err(|_| Error::InvalidIdent(ident_str.to_string()))?;

        // Build metadata isn't kept, as in `yarn npm tag add`: registries
        // never key versions with it.
        let version = match selector {
            None | Some("") | Some("*") => None,

            Some(selector) => Some(Version::from_strict_str(selector)
                .ok_or_else(|| Error::InvalidNpmUnpublishSelector(package.clone()))?),
        };

        Ok((ident, version))
    }

    /// Unpublishes one version of a package that has others, as libnpmpublish
    /// does: the version is removed from the packument, which is sent back,
    /// then its tarball is deleted.
    async fn unpublish_version(&self, editor: &PackumentEditor<'_>, ident: &Ident, packument: &mut Packument, version_key: &str) -> Result<DistTagChanges, Error> {
        let manifest
            = packument.versions_mut()
                .and_then(|versions| versions.shift_remove(version_key));

        let tarball_url = manifest.as_ref()
            .and_then(|manifest| manifest.get("dist"))
            .and_then(|dist| dist.get("tarball"))
            .and_then(Value::as_str)
            .map(|tarball_url| tarball_url.to_string());

        let highest_version
            = packument.versions().pop()
                .map(|(_, key)| key);

        let dist_tag_changes
            = packument.dist_tags_mut()
                .map(|dist_tags| update_dist_tags(dist_tags, version_key, highest_version))
                .unwrap_or(DistTagChanges {removed: vec![], latest: None});

        packument.document.shift_remove("_revisions");
        packument.document.shift_remove("_attachments");

        if self.dry_run {
            return Ok(dist_tag_changes);
        }

        let rev
            = packument.rev(ident)?;

        editor.put(&editor.revision_path(&rev), packument).await?;

        // The update gave the packument a new revision, which the registry
        // requires to delete the tarball.
        let rev
            = editor.fetch().await?.rev(ident)?;

        let tarball_name
            = tarball_url.as_deref()
                .and_then(tarball_name_from_url)
                .unwrap_or_else(|| format!("{}-{}.tgz", ident.name(), version_key));

        editor.delete(&format!("/{}/-/{}/-rev/{}", ident.to_file_string(), tarball_name, rev)).await?;

        Ok(dist_tag_changes)
    }
}

/// Removes the dist-tags pointing to the unpublished version, and moves
/// `latest` to the highest remaining version if it pointed to it, as
/// libnpmpublish does.
fn update_dist_tags(dist_tags: &mut Map<String, Value>, version_key: &str, highest_version: Option<String>) -> DistTagChanges {
    let points_to_version
        = |value: &Value| value.as_str() == Some(version_key);

    let mut removed = dist_tags.iter()
        .filter(|(_, value)| points_to_version(value))
        .map(|(tag, _)| tag.clone())
        .collect::<Vec<_>>();

    dist_tags.retain(|_, value| !points_to_version(value));

    let mut latest
        = None;

    if removed.iter().any(|tag| tag == "latest") {
        if let Some(highest_version) = highest_version {
            dist_tags.insert("latest".to_string(), Value::String(highest_version.clone()));
            removed.retain(|tag| tag != "latest");
            latest = Some(highest_version);
        }
    }

    DistTagChanges {removed, latest}
}

/// Returns the file name of a tarball from its url, which the registry uses
/// to designate the tarball to delete.
fn tarball_name_from_url(tarball_url: &str) -> Option<String> {
    let url
        = url::Url::parse(tarball_url).ok()?;

    url.path_segments()?
        .next_back()
        .filter(|segment| !segment.is_empty())
        .map(|segment| segment.to_string())
}
