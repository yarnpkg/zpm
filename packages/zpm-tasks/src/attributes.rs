use crate::ast::{Task, TaskId};
use crate::defaults::DEFAULT_TASK_ATTRIBUTE;
use crate::error::Error;

/// Attribute marking a task as persistent: a single instance of it, shared
/// by the whole project, keeps running in the background until it's stopped.
pub const PERSISTENT_ATTRIBUTE: &str = "persistent";

/// The attributes that taskfiles accept.
pub const KNOWN_ATTRIBUTES: &[&str] = &[
    DEFAULT_TASK_ATTRIBUTE,
    PERSISTENT_ATTRIBUTE,
];

/// Attributes that have been renamed, with their new name. Rather than
/// ignoring them like they would any unknown attribute, which would
/// silently change what the task does, they are reported with the name to
/// use instead.
const RENAMED_ATTRIBUTES: &[(&str, &str)] = &[
    ("long-lived", PERSISTENT_ATTRIBUTE),
];

pub fn is_persistent_task(task: &Task) -> bool {
    task.attributes.iter().any(|attr| attr.name == PERSISTENT_ATTRIBUTE)
}

/// Make sure that the attributes of a task are ones that taskfiles accept.
pub fn check_attributes(task_id: &TaskId, task: &Task) -> Result<(), Error> {
    for attribute in &task.attributes {
        if KNOWN_ATTRIBUTES.contains(&attribute.name.as_str()) {
            continue;
        }

        if let Some((_, new_name)) = RENAMED_ATTRIBUTES.iter().find(|(old_name, _)| *old_name == attribute.name) {
            return Err(Error::RenamedAttribute {
                task: task_id.clone(),
                name: attribute.name.clone(),
                new_name: new_name.to_string(),
            });
        }

        return Err(Error::UnknownAttribute {
            task: task_id.clone(),
            name: attribute.name.clone(),
        });
    }

    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ast::TaskName;
    use crate::parser::parse;
    use zpm_primitives::Ident;
    use zpm_utils::ToFileString;

    fn check(input: &str) -> Result<(), Error> {
        let task_file
            = parse(input).unwrap();

        let task_id = TaskId {
            workspace: Ident::new("my-package"),
            task_name: TaskName::new("dev").unwrap(),
        };

        check_attributes(&task_id, &task_file.tasks["dev"])
    }

    #[test]
    fn test_known_attributes() {
        assert!(check("dev:\n  vite").is_ok());
        assert!(check("@persistent\ndev:\n  vite").is_ok());
        assert!(check("@defaultTask\n@persistent\ndev: *:build").is_ok());
    }

    #[test]
    fn test_persistent_task() {
        let task_file
            = parse("@persistent\ndev:\n  vite\n\nbuild:\n  tsc").unwrap();

        assert!(is_persistent_task(&task_file.tasks["dev"]));
        assert!(!is_persistent_task(&task_file.tasks["build"]));
    }

    #[test]
    fn test_renamed_attribute() {
        let error
            = check("@long-lived\ndev:\n  vite").unwrap_err();

        assert!(matches!(&error, Error::RenamedAttribute { name, new_name, .. } if name == "long-lived" && new_name == "persistent"));
        assert_eq!(error.to_string(), "Task 'my-package:dev' is annotated with '@long-lived', which has been renamed to '@persistent'");
    }

    #[test]
    fn test_unknown_attribute() {
        let error
            = check("@persistent\n@persistant\ndev:\n  vite").unwrap_err();

        assert!(matches!(&error, Error::UnknownAttribute { task, name } if task.to_file_string() == "my-package:dev" && name == "persistant"));
        assert_eq!(error.to_string(), "Task 'my-package:dev' is annotated with '@persistant', which isn't a known attribute (expected '@defaultTask' or '@persistent')");
    }
}
