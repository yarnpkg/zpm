use std::collections::BTreeMap;
use std::collections::BTreeSet;
use std::collections::HashSet;
use std::str::FromStr;
use std::sync::LazyLock;

use zpm_formats::iter_ext::IterExt;
use zpm_formats::tar::ToTar;
use zpm_parsers::{Document, JsonDocument, Value};
use zpm_primitives::AnonymousSemverRange;
use zpm_primitives::Descriptor;
use zpm_primitives::Locator;
use zpm_primitives::PeerRange;
use zpm_primitives::Range;
use zpm_primitives::Reference;
use zpm_primitives::RegistrySemverRange;
use zpm_utils::Path;
use globset::GlobBuilder;
use globset::GlobMatcher;
use regex::Regex;
use zpm_utils::ToFileString;

use crate::lockfile::catalogs_from_config;
use crate::resolvers::catalog::lookup_catalog_entry;
use crate::resolvers::catalog::lookup_catalog_peer_range_in;
use crate::resolvers::jsr::npm_ident_for_jsr_ident;
use crate::script::ScriptEnvironment;
use crate::{
    error::Error,
    manifest::helpers::parse_manifest,
    manifest::Manifest,
    project::Project,
    project::Workspace,
};

#[derive(Default)]
struct IgnoreFiles {
    pub gitignore: bool,
    pub npmignore: bool,
}

impl IgnoreFiles {
    pub fn gitignore() -> Self {
        Self {
            gitignore: true,
            npmignore: false,
        }
    }

    pub fn npmignore() -> Self {
        Self {
            gitignore: false,
            npmignore: true,
        }
    }
}

static GLOB_ABS_REGEXP: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"^(!)?(\.{0,2}/|\.{0,2}$)?(.*)").unwrap()
});

struct PackGlob {
    pub glob_matcher: GlobMatcher,
    pub is_positive: bool,
}

impl std::fmt::Debug for PackGlob {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("PackGlob")
            .field("glob_matcher", &self.glob_matcher.glob().to_string())
            .field("is_positive", &self.is_positive)
            .finish()
    }
}

#[derive(Debug)]
struct PackIgnore {
    pub patterns: Vec<PackGlob>,
}

impl PackIgnore {
    pub fn new() -> Self {
        Self {
            patterns: vec![],
        }
    }

    pub fn add_raw(&mut self, pack_glob: PackGlob) {
        self.patterns.push(pack_glob);
    }

    pub fn add(&mut self, from_dir: &Path, pattern: &str) -> Result<(), Error> {
        let captures = GLOB_ABS_REGEXP
            .captures(pattern)
            .expect("Expected the glob regex to match");

        let prefix = &captures.get(1)
            .map(|m| m.as_str())
            .unwrap_or("");

        let is_positive =
            !prefix.contains('!');

        let is_rooted =
            captures.get(2).is_some() || pattern.contains('/');

        let mut rooted_path = match is_rooted {
            true => from_dir.with_join_str(&captures[3]),
            false => from_dir.with_join_str("**").with_join_str(&captures[3]),
        };

        self.push(&rooted_path.as_str(), is_positive);
        rooted_path.join_str("**");
        self.push(&rooted_path.as_str(), is_positive);

        Ok(())
    }

    fn push(&mut self, rooted_path: &str, is_positive: bool) {
        let nested_glob_matcher = GlobBuilder::new(&rooted_path)
            .build()
            .expect("Failed to build glob")
            .compile_matcher();

        self.patterns.push(PackGlob {
            glob_matcher: nested_glob_matcher,
            is_positive,
        });
    }

    pub fn is_ignored(&self, rel_path: &Path) -> bool {
        let last_matching_entry = self.patterns.iter().rev()
            .find(|matcher| matcher.glob_matcher.is_match(rel_path.as_str()));

        last_matching_entry
            .map(|matcher| matcher.is_positive)
            .unwrap_or(false)
    }
}

struct PackList {
    pub root_path: Path,

    pub files: Vec<Path>,
    pub ignore_files: BTreeMap<Path, IgnoreFiles>,

    pub skip_traversal_by_name: HashSet<String>,
    pub skip_traversal_by_rel_path: HashSet<Path>,
}

impl PackList {
    pub fn new(root_path: Path) -> Self {
        Self {
            root_path,

            files: vec![],
            ignore_files: BTreeMap::new(),

            skip_traversal_by_name: HashSet::new(),
            skip_traversal_by_rel_path: HashSet::new(),
        }
    }

    pub fn traverse(&mut self, rel_path: &Path) -> Result<(), Error> {
        let abs_path = self.root_path
            .with_join(rel_path);

        let directory_entries = abs_path.fs_read_dir()?
            .into_iter()
            .collect::<Result<Vec<_>, _>>()?;

        for entry in directory_entries {
            let file_type
                = entry.file_type()?;

            let file_name
                = entry.file_name()
                    .into_string()
                    .map_err(|_| Error::NonUtf8Path)?;

            let entry_rel_path = rel_path
                .with_join_str(&file_name);

            if file_type.is_dir() {
                if !self.skip_traversal_by_name.contains(&file_name) && !self.skip_traversal_by_rel_path.contains(&entry_rel_path) {
                    self.traverse(&entry_rel_path)?;
                }
            }

            if file_type.is_file() {
                if file_name == ".gitignore" {
                    self.ignore_files.entry(rel_path.clone())
                        .and_modify(|f| f.gitignore = true)
                        .or_insert(IgnoreFiles::gitignore());
                }

                if file_name == ".npmignore" {
                    self.ignore_files.entry(rel_path.clone())
                        .and_modify(|f| f.npmignore = true)
                        .or_insert(IgnoreFiles::npmignore());
                }

                self.files.push(entry_rel_path);
            }
        }

        Ok(())
    }

    pub fn load_ignore(&self, ignore: &mut PackIgnore) -> Result<(), Error> {
        for (path, ignore_files) in &self.ignore_files {
            let ignore_name = if ignore_files.npmignore {
                Some(".npmignore")
            } else if ignore_files.gitignore {
                Some(".gitignore")
            } else {
                None
            };

            if let Some(ignore_name) = ignore_name {
                let abs_glob_root = self.root_path
                    .with_join(&path);

                let ignore_file = abs_glob_root
                    .with_join_str(&ignore_name)
                    .fs_read_text_prealloc()?;

                let patterns
                    = ignore_file
                        .split('\n')
                        .map(|line| line.trim())
                        .filter(|line| !line.is_empty() && !line.starts_with('#'))
                        .map(|line| line.to_string());
                for pattern in patterns {
                    ignore.add(path, &pattern)?;
                }
            }
        }

        Ok(())
    }
}

pub struct PackResult {
    pub pack_manifest_content: String,
    pub pack_manifest: Manifest,
    pub pack_list: Vec<Path>,
    pub pack_file: Vec<u8>,
}

impl PackResult {
    pub fn resolve_out_path(&self, out_pattern: &Path) -> Result<Path, Error> {
        let package_name
            = self.pack_manifest.name.as_ref()
                .map_or_else(|| "package".to_string(), |name| name.slug());

        let package_version
            = self.pack_manifest.remote.version.as_ref()
                .map_or_else(|| "0.0.0".to_string(), |v| v.to_file_string());

        let out_str = out_pattern.to_file_string();

        let out_str = out_str.replace("%s", &package_name);
        let out_str = out_str.replace("%v", &package_version);

        Ok(Path::current_dir()?.with_join_str(&out_str))
    }
}

pub struct PackOptions {
    pub preserve_workspaces: bool,
}

// TODO: That doesn't seem a great API; feels like `find_package_script` should return a `Script` struct instead with a `run` method.
async fn run_script(project: &Project, locator: &Locator, script: &str) -> Result<(), Error> {
    ScriptEnvironment::new()?
        .with_project(&project)
        .with_package(&project, &locator)?
        .run_script(&script, &Vec::<&str>::new())
        .await?
        .ok()?;

    Ok(())
}

pub async fn pack_workspace(project: &mut Project, pack_locator: &Locator, options: &PackOptions) -> Result<PackResult, Error> {
    let prepack_script
        = project.find_package_script(pack_locator, "prepack")
            .map(Some).or_else(|e| e.ignore(|e| matches!(e, Error::ScriptNotFound(_))))?;

    let postpack_script
        = project.find_package_script(pack_locator, "postpack")
            .map(Some).or_else(|e| e.ignore(|e| matches!(e, Error::ScriptNotFound(_))))?;

    if prepack_script.is_some() || postpack_script.is_some() {
        project.lazy_install().await?;
    }

    if let Some((locator, script)) = prepack_script {
        run_script(&project, &locator, &script).await?;
    }

    let gen_result
        = gen_archive(&project, pack_locator, options).await?;

    if let Some((locator, script)) = postpack_script {
        run_script(&project, &locator, &script).await?;
    }

    Ok(gen_result)
}

async fn gen_archive(project: &Project, pack_locator: &Locator, options: &PackOptions) -> Result<PackResult, Error> {
    let active_workspace
        = project.workspace_by_locator(pack_locator)?;

    let pack_manifest_content
        = pack_manifest(project, active_workspace, options)?;

    let pack_manifest
        = parse_manifest(&pack_manifest_content)?;

    let pack_list
        = pack_list(&project, active_workspace, &pack_manifest)?;

    let mut entries
        = zpm_formats::entries_from_files(&active_workspace.path, &pack_list)?;

    let mut executable_files
        = pack_manifest.publish_config.executable_files
            .clone()
            .unwrap_or_default()
            .into_iter()
            .collect::<BTreeSet<_>>();

    if let Some(bin) = &pack_manifest.remote.bin {
        executable_files.extend(bin.paths().cloned());
    }

    for entry in entries.iter_mut() {
        if executable_files.contains(&entry.name) {
            entry.mode = 0o755;
        } else {
            entry.mode = 0o644;
        }
    }

    let manifest_entry = entries
        .iter_mut()
        .find(|entry| entry.name.basename() == Some("package.json"));

    if let Some(manifest_entry) = manifest_entry {
        manifest_entry.data = pack_manifest_content.as_bytes().into();
    }

    let pack_file = entries
        .into_iter()
        .prefix_path(&Path::from_str("package")?)
        .collect::<Vec<_>>()
        .to_tgz()?;

    Ok(PackResult {
        pack_manifest_content,
        pack_manifest,
        pack_list,
        pack_file,
    })
}

pub fn pack_manifest(project: &Project, workspace: &Workspace, options: &PackOptions) -> Result<String, Error> {
    let manifest_path = workspace.path
        .with_join_str("package.json");

    let manifest_content = manifest_path
        .fs_read_prealloc()?;
    let manifest_text
        = String::from_utf8_lossy(&manifest_content).to_string();

    let manifest: Manifest
        = parse_manifest(&manifest_text)?;

    // The object fields are copied verbatim from the raw publishConfig
    // rather than serialized back from their typed representation, which
    // doesn't always preserve the authored key order (`bin` and `browser`
    // are sorted maps). This order is semantic for `exports` and `imports`.
    let raw_manifest
        = Value::from_json_str(&manifest_text)?;

    let raw_publish_config_field = |field: &str| {
        raw_manifest.get_key("publishConfig")
            .and_then(|publish_config| publish_config.get_key(field))
            .cloned()
            .expect("The field should exist since it was parsed from the same manifest")
    };

    let mut document
        = JsonDocument::new(manifest_content)?;

    if let Some(type_) = &manifest.publish_config.type_ {
        document.set_path(
            &zpm_parsers::Path::from_segments(vec!["type".to_string()]),
            Value::String(type_.clone()),
        )?;
    }

    if let Some(main) = &manifest.publish_config.main {
        document.set_path(
            &zpm_parsers::Path::from_segments(vec!["main".to_string()]),
            Value::String(main.clone()),
        )?;
    }

    if manifest.publish_config.exports.is_some() {
        document.set_path(
            &zpm_parsers::Path::from_segments(vec!["exports".to_string()]),
            raw_publish_config_field("exports"),
        )?;
    }

    if manifest.publish_config.imports.is_some() {
        document.set_path(
            &zpm_parsers::Path::from_segments(vec!["imports".to_string()]),
            raw_publish_config_field("imports"),
        )?;
    }

    if let Some(module) = &manifest.publish_config.module {
        document.set_path(
            &zpm_parsers::Path::from_segments(vec!["module".to_string()]),
            Value::String(module.clone()),
        )?;
    }

    if manifest.publish_config.browser.is_some() {
        document.set_path(
            &zpm_parsers::Path::from_segments(vec!["browser".to_string()]),
            raw_publish_config_field("browser"),
        )?;
    }

    if manifest.publish_config.bin.is_some() {
        document.set_path(
            &zpm_parsers::Path::from_segments(vec!["bin".to_string()]),
            raw_publish_config_field("bin"),
        )?;
    }

    if let Some(types) = &manifest.publish_config.types {
        document.set_path(
            &zpm_parsers::Path::from_segments(vec!["types".to_string()]),
            Value::String(types.clone()),
        )?;
    }

    if let Some(typings) = &manifest.publish_config.typings {
        document.set_path(
            &zpm_parsers::Path::from_segments(vec!["typings".to_string()]),
            Value::String(typings.clone()),
        )?;
    }

    let hard_dependencies = vec![
        ("dependencies", manifest.remote.dependencies.iter()),
        ("devDependencies", manifest.dev_dependencies.iter()),
        ("optionalDependencies", manifest.remote.optional_dependencies.iter()),
    ];

    if !options.preserve_workspaces {
        for (field_name, dependencies) in hard_dependencies {
            for (ident, descriptor) in dependencies {
                let updated_range = match &descriptor.range {
                    Range::WorkspaceSemver(params) => {
                        Some(Range::AnonymousSemver(AnonymousSemverRange {
                            range: params.range.clone()
                        }))
                    },

                    Range::WorkspaceMagic(params) => {
                        let workspace
                            = project.workspace_by_ident(&descriptor.ident)?;

                        Some(Range::AnonymousSemver(AnonymousSemverRange {
                            range: workspace.version().cloned().unwrap_or_default().to_range(params.magic),
                        }))
                    },

                    Range::WorkspaceIdent(params) => {
                        let workspace
                            = project.workspace_by_ident(&params.ident)?;

                        Some(Range::AnonymousSemver(AnonymousSemverRange {
                            range: workspace.version().cloned().unwrap_or_default().to_range(zpm_semver::RangeKind::Exact),
                        }))
                    },

                    Range::WorkspacePath(params) => {
                        let workspace
                            = project.workspace_by_rel_path(&params.path)?;

                        Some(Range::AnonymousSemver(AnonymousSemverRange {
                            range: workspace.version().cloned().unwrap_or_default().to_range(zpm_semver::RangeKind::Exact),
                        }))
                    },

                    Range::Catalog(params) => {
                        Some(lookup_catalog_entry(project, params, ident)?)
                    },

                    Range::JsrSemver(params) => {
                        let jsr_ident = params.ident.as_ref()
                            .unwrap_or(&descriptor.ident);

                        let version = project.install_state.as_ref()
                            .and_then(|install_state| install_state.descriptor_to_locator.get(descriptor))
                            .and_then(locator_version)
                            .or_else(|| params.range.exact_version());

                        version.map(|version| {
                            Range::RegistrySemver(RegistrySemverRange {
                                ident: Some(npm_ident_for_jsr_ident(jsr_ident)),
                                range: version.to_range(zpm_semver::RangeKind::Exact),
                            })
                        })
                    },

                    _ => {
                        None
                    },
                };

                if let Some(updated_range) = updated_range {
                    document.set_path(
                        &zpm_parsers::Path::from_segments(vec![field_name.to_string(), ident.to_file_string()]),
                        Value::String(updated_range.to_file_string()),
                    )?;
                }
            }
        }
    }

    let catalogs
        = catalogs_from_config(&project.config.settings.catalogs);

    let updated_peer_dependencies = manifest.remote.peer_dependencies.iter().filter_map(|(ident, peer_range)| {
        match peer_range {
            PeerRange::Catalog(params) => {
                Some(lookup_catalog_peer_range_in(&catalogs, params, &workspace.locator(), ident, |_| {}).map(|peer_range| {
                    Descriptor::new(ident.clone(), peer_range.to_range())
                }))
            },

            PeerRange::WorkspaceMagic(params) => {
                let workspace
                    = project.workspace_by_ident(ident);

                Some(workspace.and_then(move |workspace| {
                    Ok(Descriptor::new(ident.clone(), AnonymousSemverRange {
                        range: workspace.version().cloned().unwrap_or_default().to_range(params.magic),
                    }.into()))
                }))
            },

            PeerRange::WorkspacePath(params) => {
                let workspace
                    = project.workspace_by_rel_path(&params.path);

                Some(workspace.and_then(move |workspace| {
                    Ok(Descriptor::new(ident.clone(), AnonymousSemverRange {
                        range: workspace.version().cloned().unwrap_or_default().to_range(zpm_semver::RangeKind::Exact),
                    }.into()))
                }))
            },

            PeerRange::WorkspaceSemver(params) => {
                Some(Ok(Descriptor::new(ident.clone(), AnonymousSemverRange {
                    range: params.range.clone(),
                }.into())))
            },

            _ => {
                None
            },
        }
    });

    for new_descriptor_result in updated_peer_dependencies {
        let new_descriptor
            = new_descriptor_result?;

        document.set_path(
            &zpm_parsers::Path::from_segments(vec!["peerDependencies".to_string(), new_descriptor.ident.to_file_string()]),
            Value::String(new_descriptor.range.to_file_string()),
        )?;
    }

    Ok(String::from_utf8_lossy(&document.input).to_string())
}

fn locator_version(locator: &Locator) -> Option<zpm_semver::Version> {
    match &locator.reference {
        Reference::Shorthand(params) => Some(params.version.clone()),
        Reference::Registry(params) => Some(params.version.clone()),
        _ => None,
    }
}

pub fn pack_list(project: &Project, workspace: &Workspace, manifest: &Manifest) -> Result<Vec<zpm_utils::Path>, Error> {
    let mut pack_list = PackList::new(workspace.path.clone());

    pack_list.skip_traversal_by_name.insert(".git".to_string());
    pack_list.skip_traversal_by_name.insert(".github".to_string());
    pack_list.skip_traversal_by_name.insert(".hg".to_string());
    pack_list.skip_traversal_by_name.insert(".vscode".to_string());
    pack_list.skip_traversal_by_name.insert(".yarn".to_string());
    pack_list.skip_traversal_by_name.insert("node_modules".to_string());
    pack_list.skip_traversal_by_name.insert("target".to_string());

    for workspace in &project.workspaces {
        pack_list.skip_traversal_by_rel_path.insert(workspace.rel_path.clone());
    }

    pack_list.traverse(&Path::new())?;
    pack_list.files.sort();

    let mut glob_ignore = PackIgnore::new();

    if let Some(files) = workspace.package_json().and_then(|manifest| manifest.files.as_ref()) {
        pack_list.ignore_files.remove(&Path::new());

        glob_ignore.add(&Path::new(), "*")?;

        for pattern in files {
            if pattern.starts_with('!') {
                glob_ignore.add(&Path::new(), &pattern[1..])?;
            } else {
                glob_ignore.add(&Path::new(), &format!("!{}", pattern))?;
            }
        }
    }

    pack_list.load_ignore(&mut glob_ignore)?;

    let always_ignored = GlobBuilder::new("{.#*,.DS_Store,.gitignore,.npmignore,.pnp.*,.yarnrc,yarn.lock,*.tsbuildinfo}")
        .build()
        .expect("Failed to build glob")
        .compile_matcher();

    glob_ignore.add_raw(PackGlob {
        glob_matcher: always_ignored,
        is_positive: true,
    });

    let always_allowed = GlobBuilder::new("package.json")
        .build()
        .expect("Failed to build glob")
        .compile_matcher();

    glob_ignore.add_raw(PackGlob {
        glob_matcher: always_allowed,
        is_positive: false,
    });

    let misc_files = GlobBuilder::new("{readme,licence,license,changelog}{,.*}")
        .empty_alternates(true)
        .case_insensitive(true)
        .build()
        .expect("Failed to build glob")
        .compile_matcher();

    glob_ignore.add_raw(PackGlob {
        glob_matcher: misc_files,
        is_positive: false,
    });

    let mut roots: Vec<&str> = Vec::new();

    if let Some(main) = &manifest.main {
        roots.push(main.as_str());
    }

    if let Some(exports) = &manifest.exports {
        roots.extend(exports.paths().map(|p| p.path.as_str()));
    }

    if let Some(imports) = &manifest.imports {
        roots.extend(imports.paths().map(|p| p.path.as_str()));
    }

    if let Some(browser) = &manifest.browser {
        roots.extend(browser.paths());
    }

    if let Some(module) = &manifest.module {
        roots.push(module.as_str());
    }

    if let Some(bin) = &manifest.remote.bin {
        roots.extend(bin.raw_paths().map(|p| p.path.as_str()));
    }

    if let Some(types) = &manifest.publish_config.types {
        roots.push(types.as_str());
    }

    if let Some(typings) = &manifest.publish_config.typings {
        roots.push(typings.as_str());
    }

    add_pack_root_paths(&mut glob_ignore, roots)?;

    glob_ignore.add(&Path::new(), "/package.tgz")?;

    let final_list = pack_list
        .files
        .into_iter()
        .filter(|path| !glob_ignore.is_ignored(path))
        .collect();

    Ok(final_list)
}

/// Adds each path as a `!/<path>` negative glob, which un-ignores the
/// listed manifest entry (main/exports/imports/bin/etc.) even when it
/// would otherwise be excluded by `files`. The leading `/` anchors the
/// match at the workspace root.
fn add_pack_root_paths<'a>(
    glob_ignore: &mut PackIgnore,
    paths: impl IntoIterator<Item = &'a str>,
) -> Result<(), Error> {
    for path in paths {
        glob_ignore.add(&Path::new(), &format!("!/{}", path))?;
    }
    Ok(())
}
