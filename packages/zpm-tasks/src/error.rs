use zpm_primitives::Ident;
use zpm_utils::ToFileString;

use crate::ast::{TaskId, TaskName};
use crate::attributes::KNOWN_ATTRIBUTES;

#[derive(thiserror::Error, Debug, Clone)]
pub enum Error {
    #[error("Parse error at line {line}: {message}")]
    ParseError { line: usize, message: String },

    #[error("Invalid attribute syntax: {0}")]
    InvalidAttribute(String),

    #[error("Invalid task header: {0}")]
    InvalidTaskHeader(String),

    #[error("Invalid dependency: {0}")]
    InvalidDependency(String),

    #[error("Invalid ident glob: {0}")]
    InvalidIdentGlob(String),

    #[error("Unexpected indented line outside of task at line {0}")]
    UnexpectedIndent(usize),

    #[error("Orphaned attributes at end of file (no task follows)")]
    OrphanedAttributes,

    #[error("Duplicate dependency '{name}' in task at line {line}")]
    DuplicateDependency { line: usize, name: String },

    #[error("Workspace not found: {}", .0.as_str())]
    WorkspaceNotFound(Ident),

    #[error("Task '{}' not found in workspace '{}'", task_name.as_str(), workspace.as_str())]
    TaskNotFound { workspace: Ident, task_name: TaskName },

    #[error("Cannot depend on tasks of '{}' from '{}': not listed as a dependency", dependency.as_str(), workspace.as_str())]
    DependencyNotListed { workspace: Ident, dependency: Ident },

    #[error("Cannot depend on tasks of '{}' from '{}': no workspace has this name", dependency.as_str(), workspace.as_str())]
    DependencyWorkspaceNotFound { workspace: Ident, dependency: Ident },

    #[error("Cycle detected: {}", format_cycle(.0))]
    CycleDetected(Vec<TaskId>),

    #[error("Task '{}' lists '{}' before '{}', but {}", task.to_file_string(), first.to_file_string(), second.to_file_string(), format_constraints(.constraints))]
    OrderConflict { task: TaskId, first: TaskId, second: TaskId, constraints: Vec<OrderConstraint> },

    #[error("Cannot include '{}' from '{}': not listed as a dependency", include_ident.as_str(), workspace.as_str())]
    IncludeNotDependency { workspace: Ident, include_ident: Ident },

    #[error("Cannot load included taskfile '{}' from workspace '{}'", path, workspace.as_str())]
    IncludeLoadError { workspace: Ident, path: String },

    #[error("Task '{}' is annotated with '@{}', which has been renamed to '@{}'", task.to_file_string(), name, new_name)]
    RenamedAttribute { task: TaskId, name: String, new_name: String },

    #[error("Task '{}' is annotated with '@{}', which isn't a known attribute (expected {})", task.to_file_string(), name, format_known_attributes())]
    UnknownAttribute { task: TaskId, name: String },
}

fn format_known_attributes() -> String {
    let names: Vec<String>
        = KNOWN_ATTRIBUTES.iter().map(|name| format!("'@{}'", name)).collect();

    match names.split_last() {
        Some((last, rest)) if !rest.is_empty() => format!("{} or {}", rest.join(", "), last),
        _ => names.join(""),
    }
}

/// A reason why `task` can only run after `after`: it depends on it, or the
/// sequential dependencies of `listed_by` put it later.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct OrderConstraint {
    pub task: TaskId,
    pub after: TaskId,
    pub listed_by: Option<TaskId>,
}

fn format_constraints(constraints: &[OrderConstraint]) -> String {
    let parts: Vec<String>
        = constraints.iter().map(|constraint| match &constraint.listed_by {
            Some(listed_by) => format!("'{}' lists '{}' before '{}'", listed_by.to_file_string(), constraint.after.to_file_string(), constraint.task.to_file_string()),
            None => format!("'{}' depends on '{}'", constraint.task.to_file_string(), constraint.after.to_file_string()),
        }).collect();

    parts.join(" and ")
}

fn format_cycle(cycle: &[TaskId]) -> String {
    let mut parts: Vec<String>
        = cycle.iter().map(|t| t.to_file_string()).collect();

    if let Some(first) = cycle.first() {
        parts.push(first.to_file_string());
    }

    parts.join(" -> ")
}
