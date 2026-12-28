//! Makes the manifests of the crates of a git repository stand on their own.
//!
//! These crates are installed without the rest of their repository, like the
//! ones of the registry, so their manifest can't inherit anything from the
//! workspace it's part of there. `cargo publish` and `cargo vendor` do the
//! same.

use toml_edit::{Array, DocumentMut, InlineTable, Item, TableLike, Value};
use zpm_utils::{FromFileString, Path, ToFileString};

/// Cargo still accepts the names with an underscore in the older editions.
const DEPENDENCY_TABLES: &[&str] = &[
    "dependencies",
    "build-dependencies",
    "build_dependencies",
    "dev-dependencies",
    "dev_dependencies",
];

/// The fields of the package that are paths.
const PATH_FIELDS: &[&str] = &["readme", "license-file"];

/// The root manifest of a workspace, and the folder it's in.
pub struct WorkspaceRoot<'a> {
    pub document: &'a DocumentMut,
    pub path: &'a Path,
}

impl WorkspaceRoot<'_> {
    fn get(&self, keys: &[&str]) -> Option<&Item> {
        keys.iter()
            .try_fold(self.document.get("workspace")?, |item, key| item.get(key))
    }

    /// A path written relatively to the root of the workspace, as one of
    /// its crates has to write it.
    fn relocate(&self, crate_path: &Path, path: &str) -> Option<String> {
        // Only the absolute paths can be compared
        let root
            = Path::from_file_string("/").ok()?;

        let path = root
            .with_join(self.path)
            .with_join_str(path)
            .relative_to(&root.with_join(crate_path))
            .ok()?;

        Some(path.to_file_string())
    }
}

/// The tables of dependencies of a manifest, including those of its
/// `[target.<target>]` tables.
pub fn dependency_tables(document: &DocumentMut) -> Vec<Vec<String>> {
    let targets = document.get("target")
        .and_then(|targets| targets.as_table_like())
        .into_iter()
        .flat_map(|targets| targets.iter())
        .map(|(target, _)| vec!["target".to_string(), target.to_string()]);

    std::iter::once(vec![])
        .chain(targets)
        .flat_map(|parent| DEPENDENCY_TABLES.iter().map(move |name| [parent.clone(), vec![name.to_string()]].concat()))
        .filter(|path| find_table(document, path).is_some())
        .collect()
}

pub fn find_table<'a>(document: &'a DocumentMut, path: &[String]) -> Option<&'a dyn TableLike> {
    path.iter()
        .try_fold(document.as_item(), |item, key| item.get(key))?
        .as_table_like()
}

pub fn find_table_mut<'a>(document: &'a mut DocumentMut, path: &[String]) -> Option<&'a mut dyn TableLike> {
    path.iter()
        .try_fold(document.as_item_mut(), |item, key| item.get_mut(key))?
        .as_table_like_mut()
}

fn is_inherited(item: &Item) -> bool {
    item.get("workspace").and_then(|value| value.as_bool()) == Some(true)
}

/// The manifest of a crate, `crate_path` being the folder it's in, with what
/// it inherits from its workspace written down. The paths are all relative
/// to the root of the repository.
pub fn normalize_manifest(document: &DocumentMut, crate_path: &Path, workspace: Option<&WorkspaceRoot<'_>>) -> Result<String, String> {
    let mut document
        = document.clone();

    let missing
        = |name: &str| format!("`{}` is inherited from a workspace that doesn't set it", name);

    let package = document.get_mut("package")
        .and_then(|package| package.as_table_like_mut())
        .ok_or("it doesn't have a `[package]` table")?;

    package.remove("workspace");

    let inherited_fields = package.iter()
        .filter(|(_, item)| is_inherited(item))
        .map(|(key, _)| key.to_string())
        .collect::<Vec<_>>();

    for key in inherited_fields {
        let inherited = workspace
            .and_then(|workspace| Some((workspace, workspace.get(&["package", &key])?)))
            .ok_or_else(|| missing(&key))?;

        let (workspace, value)
            = inherited;

        let relocated = value.as_str()
            .filter(|_| PATH_FIELDS.contains(&key.as_str()))
            .and_then(|path| workspace.relocate(crate_path, path));

        let value = match relocated {
            Some(path) => toml_edit::value(path),
            None => value.clone(),
        };

        package.insert(&key, value);
    }

    for path in dependency_tables(&document) {
        let table = find_table_mut(&mut document, &path)
            .expect("Assertion failed: The table was found before");

        let inherited_names = table.iter()
            .filter(|(_, item)| is_inherited(item))
            .map(|(name, _)| name.to_string())
            .collect::<Vec<_>>();

        for name in inherited_names {
            let (workspace, inherited) = workspace
                .and_then(|workspace| Some((workspace, workspace.get(&["dependencies", &name])?)))
                .ok_or_else(|| missing(&name))?;

            let dependency
                = merge_dependency(workspace, crate_path, inherited, &table.get(&name).unwrap().clone())
                    .ok_or_else(|| format!("`{}` can't be read", name))?;

            table.insert(&name, toml_edit::value(dependency));
        }
    }

    if document.get("lints").is_some_and(is_inherited) {
        match workspace.and_then(|workspace| workspace.get(&["lints"])) {
            Some(lints) => {document.insert("lints", lints.clone());},
            None => {document.remove("lints");},
        }
    }

    // These only matter at the root of a workspace
    for key in ["workspace", "patch", "replace"] {
        document.remove(key);
    }

    Ok(document.to_string())
}

/// Same as `manifest::inherit_dependency`, on the text of the manifests.
fn merge_dependency(workspace: &WorkspaceRoot<'_>, crate_path: &Path, inherited: &Item, own: &Item) -> Option<InlineTable> {
    let mut merged
        = InlineTable::new();

    match inherited.as_str() {
        Some(version) => {
            merged.insert("version", version.into());
        },

        None => {
            for (key, item) in inherited.as_table_like()?.iter() {
                // The older editions accept both
                let key = match key {
                    "default_features" => "default-features",
                    key => key,
                };

                merged.insert(key, item.clone().into_value().ok()?);
            }
        },
    }

    if let Some(path) = merged.get("path").and_then(|path| path.as_str()) {
        let path
            = workspace.relocate(crate_path, path)?;

        merged.insert("path", path.into());
    }

    let own_default_features = own.get("default-features")
        .or_else(|| own.get("default_features"))
        .and_then(|value| value.as_bool());

    if merged.get("default-features").and_then(|value| value.as_bool()) == Some(false) && own_default_features == Some(true) {
        merged.remove("default-features");
    }

    if let Some(own_features) = own.get("features").and_then(|features| features.as_array()) {
        let mut features = merged.get("features")
            .and_then(|features| features.as_array())
            .cloned()
            .unwrap_or_else(Array::new);

        features.extend(own_features.iter().cloned());
        merged.insert("features", Value::Array(features));
    }

    merged.remove("optional");

    for key in ["optional", "public"] {
        if let Some(value) = own.get(key).and_then(|value| value.as_value()) {
            merged.insert(key, value.clone());
        }
    }

    Some(merged)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn normalize(manifest: &str, workspace: &str) -> Result<String, String> {
        let document
            = workspace.parse::<DocumentMut>().unwrap();
        let root
            = Path::new();

        normalize_manifest(
            &manifest.parse().unwrap(),
            &Path::from_file_string("crates/app").unwrap(),
            Some(&WorkspaceRoot {document: &document, path: &root}),
        )
    }

    const WORKSPACE: &str = r#"
[workspace]
members = ["crates/*"]

[workspace.package]
version = "1.2.3"
authors = ["Someone"]
readme = "README.md"

[workspace.dependencies]
log = "0.4"
core = { path = "crates/core", version = "1", default-features = false, features = ["a"] }
serde = { version = "1", default-features = false }

[workspace.lints.rust]
unused = "allow"
"#;

    #[test]
    fn it_should_write_down_what_a_crate_inherits() {
        let normalized = normalize(r#"
[package]
name = "app"
workspace = "../.."
version.workspace = true
authors = { workspace = true }
readme.workspace = true
edition = "2021"

[lints]
workspace = true

[dependencies]
log.workspace = true
core = { workspace = true, features = ["b"], optional = true }

[target.'cfg(unix)'.dependencies]
serde = { workspace = true, default-features = true }

[patch.crates-io]
log = { path = "log" }
"#, WORKSPACE).unwrap();

        let actual
            = normalized.parse::<toml_edit::DocumentMut>().unwrap();

        let get = |keys: &[&str]| keys.iter()
            .fold(actual.as_item(), |item, key| &item[*key])
            .clone()
            .into_value()
            .unwrap()
            .to_string()
            .trim()
            .to_string();

        assert_eq!(get(&["package", "version"]), r#""1.2.3""#);
        assert_eq!(get(&["package", "authors"]), r#"["Someone"]"#);
        assert_eq!(get(&["package", "readme"]), r#""../../README.md""#);
        assert_eq!(get(&["lints", "rust", "unused"]), r#""allow""#);
        assert_eq!(get(&["dependencies", "log", "version"]), r#""0.4""#);
        assert_eq!(get(&["dependencies", "core", "path"]), r#""../core""#);
        assert_eq!(get(&["dependencies", "core", "default-features"]), "false");
        assert_eq!(get(&["dependencies", "core", "optional"]), "true");
        assert_eq!(actual["dependencies"]["core"]["features"].as_array().unwrap().iter().filter_map(|feature| feature.as_str()).collect::<Vec<_>>(), vec!["a", "b"]);
        assert!(actual["target"]["cfg(unix)"]["dependencies"]["serde"].get("default-features").is_none());

        assert!(!normalized.contains("workspace"), "{normalized}");
        assert!(!normalized.contains("patch"), "{normalized}");
    }

    #[test]
    fn it_should_refuse_what_the_workspace_does_not_have() {
        assert!(normalize("[package]\nname = \"app\"\nedition.workspace = true\n", WORKSPACE).unwrap_err().contains("`edition`"));
        assert!(normalize("[package]\nname = \"app\"\n[dependencies]\nrand.workspace = true\n", WORKSPACE).unwrap_err().contains("`rand`"));
    }

    #[test]
    fn it_should_leave_the_other_manifests_alone() {
        let manifest
            = "[package]\nname = \"app\" # Comment\n\n[dependencies]\nlog = \"0.4\"\n";

        assert_eq!(normalize(manifest, WORKSPACE).unwrap(), manifest);
    }
}
