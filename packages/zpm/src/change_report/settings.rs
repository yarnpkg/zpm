//! The settings the branch changes in the configuration of the project.

use serde::Serialize;
use zpm_config::{Configuration, Settings, Source};
use zpm_utils::RedactionScope;

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct SettingChange {
    pub name: String,

    /// The value on the base, as JSON; none when it was the default one
    pub from: Option<String>,

    pub to: Option<String>,
}

/// The configurations to compare, along with the folder each was loaded
/// from: the base is loaded from a temporary copy of the project, whose path
/// ends up in the settings that are paths.
pub struct LoadedConfiguration<'a> {
    pub configuration: &'a Configuration,
    pub cwd: String,
}

/// The value a configuration has for a setting, as JSON, with the folder
/// it was loaded from replaced by the one of the project; none when it's
/// the default one.
fn value(loaded: &LoadedConfiguration<'_>, project_cwd: &str, name: &str) -> Option<String> {
    let entry
        = loaded.configuration.get(&[name]).ok()?;

    if matches!(entry.source, Source::Default) {
        return None;
    }

    Some(entry.value.export(true).replace(&loaded.cwd, project_cwd))
}

/// The settings whose value the configuration of the project changed. Both
/// configurations are loaded with the same configuration of the user and
/// the same environment, so whatever differs comes from the project (which
/// also covers the lists and maps, whose source is always reported as
/// mixed). Secrets are told apart from their actual values, but only
/// appear redacted.
pub fn diff_settings(base: &LoadedConfiguration<'_>, head: &LoadedConfiguration<'_>) -> Vec<SettingChange> {
    let mut changes
        = Vec::new();

    for name in Settings::setting_names() {
        let is_changed = {
            let _scope
                = RedactionScope::new(false);

            value(base, &head.cwd, name) != value(head, &head.cwd, name)
        };

        if !is_changed {
            continue;
        }

        let _scope
            = RedactionScope::new(true);

        changes.push(SettingChange {
            name: name.to_string(),
            from: value(base, &head.cwd, name),
            to: value(head, &head.cwd, name),
        });
    }

    changes
}
