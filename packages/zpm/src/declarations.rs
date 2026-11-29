use std::{collections::BTreeMap, sync::Arc};

use zpm_config::Configuration;
use zpm_parsers::{DataDocument, Document, JsonDocument, Value, YamlDocument};
use zpm_primitives::{Descriptor, Ident, Range};
use zpm_utils::{FromFileString, IoResultExt, Path, ToFileString};

use crate::{
    error::Error,
    manifest::HardDependencyKind,
    manifest_update::ManifestUpdate,
    project::Project,
};

/**
 * Where a project declares one of its dependencies.
 */
#[derive(Clone, Debug)]
pub enum DeclarationSource {
    /// A dependency field of a workspace manifest
    Manifest(HardDependencyKind),

    /// An entry of a workspace profile, which the configuration file of the
    /// project provides to the workspaces extending the profile
    Profile(String),

    /// An entry of a catalog of the configuration file of the project, which
    /// the `catalog:` ranges stand for
    Catalog(String),
}

/**
 * A dependency, as the project declares it: the file and the field that
 * hold it, its name, and its range as it's written (including what may wrap
 * it: a patch, an alias, a reference to a catalog, ...).
 *
 * Commands that work on "the dependencies of the project" should work on
 * this list rather than on the manifests, since not all dependencies are
 * declared there.
 */
#[derive(Clone, Debug)]
pub struct Declaration {
    pub source: DeclarationSource,

    /// The file that holds the declaration
    pub file_path: Path,

    /// The path of the declaration within that file
    pub field_path: zpm_parsers::Path,

    pub ident: Ident,
    pub range: Range,
}

impl Declaration {
    /**
     * List the dependencies declared by the workspaces (`dependencies`,
     * `optionalDependencies`, `devDependencies`; peer dependencies aren't
     * dependencies the project installs by itself) and by the configuration
     * file of the project (workspace profiles and catalogs).
     */
    pub fn list(project: &Project) -> Result<Vec<Declaration>, Error> {
        let mut declarations
            = Vec::new();

        for workspace in &project.workspaces {
            let manifest_path
                = workspace.manifest_path();

            for dependency in workspace.manifest.iter_hard_dependencies() {
                declarations.push(Declaration {
                    source: DeclarationSource::Manifest(dependency.kind),
                    file_path: manifest_path.clone(),
                    field_path: zpm_parsers::Path::from_segments(vec![dependency.kind.to_str().to_string(), dependency.ident.to_file_string()]),
                    ident: dependency.ident.clone(),
                    range: dependency.descriptor.range.clone(),
                });
            }
        }

        // Settings can come from other places (the home folder, the
        // environment), but only those written in the configuration file of
        // the project are declarations of the project.
        let rc_path
            = project.config.project_config_path.as_ref();

        let rc_content = rc_path
            .map(|rc_path| rc_path.fs_read_text().ok_missing())
            .transpose()?
            .flatten();

        if let (Some(rc_path), Some(rc_content)) = (rc_path, rc_content) {
            declarations.extend(Declaration::list_configuration(rc_path, &rc_content)?);
        }

        Ok(declarations)
    }

    /**
     * List the dependencies declared by a configuration file: the entries of
     * its workspace profiles, and those of its catalogs.
     */
    fn list_configuration(rc_path: &Path, rc_content: &str) -> Result<Vec<Declaration>, Error> {
        let rc: serde_yaml::Value
            = YamlDocument::hydrate_from_str(rc_content)?;

        let mut declarations
            = Vec::new();

        let mut push_entries = |source: DeclarationSource, segments: &[&str], entries: Option<&serde_yaml::Value>| {
            let entries = entries
                .and_then(|entries| entries.as_mapping());

            for (name, range) in entries.into_iter().flatten() {
                // Ranges such as `1` are numbers as far as YAML is concerned
                let range = match range {
                    serde_yaml::Value::String(range) => Some(range.clone()),
                    serde_yaml::Value::Number(range) => Some(range.to_string()),
                    _ => None,
                };

                let (Some(name), Some(range)) = (name.as_str(), range) else {
                    continue;
                };

                let Ok(range) = Range::from_file_string(&range) else {
                    continue;
                };

                let field_path = segments.iter()
                    .chain(std::iter::once(&name))
                    .map(|segment| segment.to_string())
                    .collect();

                declarations.push(Declaration {
                    source: source.clone(),
                    file_path: rc_path.clone(),
                    field_path: zpm_parsers::Path::from_segments(field_path),
                    ident: Ident::new(name),
                    range,
                });
            }
        };

        let named_entries = |setting: &str| rc.get(setting)
            .and_then(|entries| entries.as_mapping())
            .into_iter()
            .flatten()
            .filter_map(|(name, value)| Some((name.as_str()?, value)));

        for (profile, definition) in named_entries("workspaceProfiles") {
            push_entries(DeclarationSource::Profile(profile.to_string()), &["workspaceProfiles", profile, "devDependencies"], definition.get("devDependencies"));
        }

        // The `catalog` setting is another way to write the `default` catalog
        push_entries(DeclarationSource::Catalog("default".to_string()), &["catalog"], rc.get("catalog"));

        for (catalog, entries) in named_entries("catalogs") {
            push_entries(DeclarationSource::Catalog(catalog.to_string()), &["catalogs", catalog], Some(entries));
        }

        Ok(declarations)
    }

    /// The dependency this declaration stands for
    pub fn descriptor(&self) -> Descriptor {
        Descriptor::new(self.ident.clone(), self.range.clone())
    }

    /**
     * Write new ranges for the given declarations, each kind of file being
     * updated in place by the editor that preserves its formatting. The
     * files are written through the given update, which restores them if
     * the install that follows fails; that goes for the configuration file
     * as much as for the manifests.
     */
    pub fn write_ranges(manifest_update: &mut ManifestUpdate, changes: &[(&Declaration, Range)]) -> Result<(), Error> {
        let mut changes_by_file: BTreeMap<&Path, Vec<&(&Declaration, Range)>>
            = BTreeMap::new();

        for change in changes {
            changes_by_file.entry(&change.0.file_path)
                .or_default()
                .push(change);
        }

        for (file_path, file_changes) in changes_by_file {
            let is_manifest
                = file_changes.iter().all(|(declaration, _)| matches!(declaration.source, DeclarationSource::Manifest(_)));

            if is_manifest {
                Declaration::write_manifest_ranges(manifest_update, file_path, &file_changes)?;
            } else {
                Declaration::write_configuration_ranges(manifest_update, file_path, &file_changes)?;
            }
        }

        Ok(())
    }

    fn write_manifest_ranges(manifest_update: &mut ManifestUpdate, manifest_path: &Path, changes: &[&(&Declaration, Range)]) -> Result<(), Error> {
        let manifest_content = manifest_path
            .fs_read_prealloc()?;

        let mut document
            = JsonDocument::new(manifest_content)?;

        for (declaration, range) in changes {
            document.update_path(
                &declaration.field_path,
                Value::String(range.to_file_string()),
            )?;
        }

        manifest_update
            .write(manifest_path, &document.input)?;

        Ok(())
    }

    fn write_configuration_ranges(manifest_update: &mut ManifestUpdate, rc_path: &Path, changes: &[&(&Declaration, Range)]) -> Result<(), Error> {
        let mut rc_content = rc_path
            .fs_read_text()?;

        for (declaration, range) in changes {
            rc_content = DataDocument::update_document_field(
                &rc_content,
                declaration.field_path.clone(),
                Value::String(range.to_file_string()),
            )?;
        }

        Configuration::validate(rc_path, &rc_content)
            .map_err(|e| Error::ConfigurationParseError(Arc::new(e)))?;

        manifest_update
            .write(rc_path, rc_content.as_bytes())?;

        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use zpm_utils::{Path, ToFileString};

    use super::{Declaration, DeclarationSource};

    fn list(rc_content: &str) -> Vec<(String, String, String)> {
        let rc_path
            = Path::try_from("/project/.yarnrc.yml").unwrap();

        Declaration::list_configuration(&rc_path, rc_content).unwrap()
            .into_iter()
            .map(|declaration| (declaration.field_path.segments().join(" > "), declaration.ident.to_file_string(), declaration.range.to_file_string()))
            .collect()
    }

    fn entry(field_path: &str, ident: &str, range: &str) -> (String, String, String) {
        (field_path.to_string(), ident.to_string(), range.to_string())
    }

    #[test]
    fn lists_the_entries_of_profiles_and_catalogs() {
        let declarations = list(concat!(
            "enableScripts: false\n",
            "\n",
            "workspaceProfiles:\n",
            "  default:\n",
            "    devDependencies:\n",
            "      \"@yarnpkg/node\": builtin:^24.0.0\n",
            "  testing:\n",
            "    extends:\n",
            "      - default\n",
            "    devDependencies:\n",
            "      chai: patch:chai@^5.0.0#~/patches/chai.patch\n",
            "\n",
            "catalog:\n",
            "  react: ^19.0.0\n",
            "\n",
            "catalogs:\n",
            "  legacy:\n",
            "    react: npm:^18.0.0\n",
            "    lodash: 4\n",
        ));

        assert_eq!(declarations, vec![
            entry("workspaceProfiles > default > devDependencies > @yarnpkg/node", "@yarnpkg/node", "builtin:^24.0.0"),
            entry("workspaceProfiles > testing > devDependencies > chai", "chai", "patch:chai%40%5E5.0.0#~/patches/chai.patch"),
            entry("catalog > react", "react", "^19.0.0"),
            entry("catalogs > legacy > react", "react", "npm:^18.0.0"),
            entry("catalogs > legacy > lodash", "lodash", "4"),
        ]);
    }

    #[test]
    fn tells_where_each_entry_comes_from() {
        let rc_path
            = Path::try_from("/project/.yarnrc.yml").unwrap();

        let declarations = Declaration::list_configuration(&rc_path, concat!(
            "workspaceProfiles:\n",
            "  testing:\n",
            "    devDependencies:\n",
            "      chai: ^5.0.0\n",
            "catalog:\n",
            "  react: ^19.0.0\n",
            "catalogs:\n",
            "  legacy:\n",
            "    react: ^18.0.0\n",
        )).unwrap();

        assert!(matches!(&declarations[0].source, DeclarationSource::Profile(profile) if profile == "testing"));
        assert!(matches!(&declarations[1].source, DeclarationSource::Catalog(catalog) if catalog == "default"));
        assert!(matches!(&declarations[2].source, DeclarationSource::Catalog(catalog) if catalog == "legacy"));

        assert!(declarations.iter().all(|declaration| declaration.file_path == rc_path));
    }

    #[test]
    fn supports_configuration_files_written_as_json() {
        let declarations
            = list("{\"catalog\": {\"react\": \"^19.0.0\"}, \"workspaceProfiles\": {\"testing\": {\"devDependencies\": {\"chai\": \"^5.0.0\"}}}}");

        assert_eq!(declarations, vec![
            entry("workspaceProfiles > testing > devDependencies > chai", "chai", "^5.0.0"),
            entry("catalog > react", "react", "^19.0.0"),
        ]);
    }

    #[test]
    fn ignores_configuration_files_without_declarations() {
        assert_eq!(list(""), vec![]);
        assert_eq!(list("enableScripts: false\n"), vec![]);
        assert_eq!(list("workspaceProfiles:\n  testing:\n    extends:\n      - default\n"), vec![]);
    }
}
