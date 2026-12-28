use std::{collections::{BTreeMap, BTreeSet}, sync::Arc};

use zpm_config::Configuration;
use zpm_parsers::{DataDocument, Value, YamlDocument};
use zpm_primitives::{Descriptor, EcosystemName, Ident, Range};
use zpm_utils::{FromFileString, IoResultExt, Path, ToFileString};

use crate::{
    ecosystems::{BareRange, DependencyScope, EcosystemExt, EcosystemRange},
    error::Error,
    lockfile::workspace_profiles_from_config,
    manifest::HardDependencyKind,
    manifest_update::ManifestUpdate,
    project::Project,
    resolvers::{catalog::catalog_name, workspace::applicable_profiles},
};

/**
 * Where a project declares one of its dependencies.
 */
#[derive(Clone, Debug)]
pub enum DeclarationSource {
    /// A dependency field of a workspace package.json
    Manifest(HardDependencyKind),

    /// A dependency table of a Cargo.toml: the one of a crate, or the
    /// `[workspace.dependencies]` the crate inherits the dependency from
    CargoManifest(String),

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

    /// The workspace whose manifest declares the dependency, which writes
    /// its new ranges; none for the configuration file of the project
    pub workspace: Option<Ident>,

    /// The file that holds the declaration
    pub file_path: Path,

    /// The path of the declaration within that file
    pub field_path: zpm_parsers::Path,

    pub ident: Ident,
    pub range: Range,

    /// What the dependency is about when its range doesn't say it
    pub scope: DependencyScope,
}

impl Declaration {
    /// The ecosystem of the dependency: the one its range names, or the one
    /// of whatever declares it.
    pub fn ecosystem(&self) -> EcosystemName {
        let descriptor
            = self.descriptor();

        EcosystemRange::of(&descriptor.unpatched().range)
            .filter(|range| range.ecosystem() != EcosystemName::DEFAULT)
            .map_or(self.scope.ecosystem, |range| range.ecosystem())
    }

    /**
     * List the dependencies declared by the workspaces (`dependencies`,
     * `optionalDependencies`, `devDependencies`; peer dependencies aren't
     * dependencies the project installs by itself) and by the configuration
     * file of the project (workspace profiles and catalogs).
     *
     * Only the manifests of the given ecosystems are looked at. The entries
     * of the profiles are part of the ecosystems of the workspaces extending
     * them, and those of the catalogs of the ecosystems of the workspaces
     * referencing them. The entries that nothing uses yet are assumed to be
     * for the first of the given ecosystems; the profiles only if it's the
     * default one.
     */
    pub fn list(project: &Project, ecosystems: &BTreeSet<EcosystemName>) -> Result<Vec<Declaration>, Error> {
        let mut declarations
            = project.list_declarations(ecosystems)?;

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
            let configuration
                = Declaration::list_configuration(rc_path, &rc_content)?;

            let profile_scopes
                = Declaration::list_profile_scopes(project)?;
            let catalog_scopes
                = Declaration::list_catalog_scopes(project, &configuration, &profile_scopes);

            for mut declaration in configuration {
                let (scopes, unused_ecosystem) = match &declaration.source {
                    DeclarationSource::Profile(profile)
                        => (profile_scopes.get(profile), ecosystems.get(&EcosystemName::DEFAULT)),
                    DeclarationSource::Catalog(catalog)
                        => (catalog_scopes.get(&(catalog.clone(), declaration.ident.clone())), ecosystems.first()),
                    DeclarationSource::Manifest(_) | DeclarationSource::CargoManifest(_)
                        => (None, None),
                };

                let scope = match scopes {
                    Some(scopes) => {
                        let used_ecosystems = scopes.iter()
                            .map(|scope| scope.ecosystem)
                            .collect::<BTreeSet<_>>();

                        // Each of them would read the range differently
                        if used_ecosystems.len() > 1 && BareRange::of(&declaration.range).is_some() {
                            return Err(Error::AmbiguousBareRange(declaration.descriptor(), used_ecosystems.into_iter().collect()));
                        }

                        DependencyScope::merge(scopes, ecosystems)
                    },

                    None => unused_ecosystem.map(|ecosystem| DependencyScope {ecosystem: *ecosystem, islands: BTreeSet::new()}),
                };

                if let Some(scope) = scope {
                    declaration.scope = scope;
                    declarations.push(declaration);
                }
            }
        }

        Ok(declarations)
    }

    /**
     * What the workspaces that each profile applies to are about. The
     * profiles add dependencies to what comes from a package.json, so the
     * crates don't count.
     */
    fn list_profile_scopes(project: &Project) -> Result<BTreeMap<String, Vec<DependencyScope>>, Error> {
        let profiles
            = workspace_profiles_from_config(&project.config.settings.workspace_profiles);

        let mut profile_scopes: BTreeMap<String, Vec<DependencyScope>>
            = BTreeMap::new();

        for workspace in &project.workspaces {
            let scope
                = project.dependency_scope(workspace);

            let Some(manifest) = workspace.package_json() else {
                continue;
            };

            for profile in applicable_profiles(&profiles, manifest)? {
                profile_scopes.entry(profile.to_string())
                    .or_default()
                    .push(scope.clone());
            }
        }

        Ok(profile_scopes)
    }

    /**
     * What the workspaces referencing each entry of the catalogs are about,
     * whether they do it themselves or through a profile.
     */
    fn list_catalog_scopes(project: &Project, configuration: &[Declaration], profile_scopes: &BTreeMap<String, Vec<DependencyScope>>) -> BTreeMap<(String, Ident), Vec<DependencyScope>> {
        let mut catalog_scopes: BTreeMap<(String, Ident), Vec<DependencyScope>>
            = BTreeMap::new();

        let mut push_scopes = |descriptor: &Descriptor, scopes: &[DependencyScope]| {
            if let Range::Catalog(params) = &descriptor.unpatched().range {
                catalog_scopes.entry((catalog_name(params).to_string(), descriptor.ident.clone()))
                    .or_default()
                    .extend_from_slice(scopes);
            }
        };

        for workspace in &project.workspaces {
            let scope
                = project.dependency_scope(workspace);

            for dependency in workspace.package_json().into_iter().flat_map(|manifest| manifest.iter_hard_dependencies()) {
                push_scopes(dependency.descriptor, std::slice::from_ref(&scope));
            }
        }

        for declaration in configuration {
            if let DeclarationSource::Profile(profile) = &declaration.source {
                push_scopes(&declaration.descriptor(), profile_scopes.get(profile).map_or(&[], |scopes| scopes.as_slice()));
            }
        }

        catalog_scopes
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
                    workspace: None,
                    file_path: rc_path.clone(),
                    field_path: zpm_parsers::Path::from_segments(field_path),
                    ident: Ident::new(name),
                    range,
                    scope: DependencyScope::default(),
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

    /// The range of the package the dependency is about, patches set aside,
    /// with the protocol it goes without
    pub fn qualified_range(&self) -> Result<Range, Error> {
        self.scope.ecosystem.qualify_range(&self.ident, &self.descriptor().unpatched().range)
    }

    /// What to write for the dependency to have this range, the patch it may
    /// be wrapped in being kept. None if it's the one it already has.
    pub fn range_change(&self, range: &Range) -> Result<Option<Range>, Error> {
        let descriptor
            = self.descriptor();
        let previous_range
            = &descriptor.unpatched().range;

        let declare_range
            = |range: &Range| self.scope.ecosystem.declare_range(range, Some(previous_range));

        let new_range
            = declare_range(range);

        if new_range == declare_range(&self.qualified_range()?) {
            return Ok(None);
        }

        Ok(Some(new_range.replacing(&self.range)))
    }

    /**
     * Write new ranges for the given declarations, each kind of file being
     * updated in place by the editor that preserves its formatting. The
     * files are written through the given update, which restores them if
     * the install that follows fails; that goes for the configuration file
     * as much as for the manifests.
     */
    pub fn write_ranges(project: &Project, manifest_update: &mut ManifestUpdate, changes: &[(&Declaration, Range)]) -> Result<(), Error> {
        let mut changes_by_file: BTreeMap<&Path, Vec<&(&Declaration, Range)>>
            = BTreeMap::new();

        for change in changes {
            changes_by_file.entry(&change.0.file_path)
                .or_default()
                .push(change);
        }

        for (file_path, file_changes) in changes_by_file {
            // All the declarations of a file come from the same kind of source
            match &file_changes[0].0.workspace {
                Some(workspace)
                    => project.workspace_by_ident(workspace)?.manifest.write_ranges(manifest_update, file_path, &file_changes)?,

                None
                    => Declaration::write_configuration_ranges(manifest_update, file_path, &file_changes)?,
            }
        }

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
