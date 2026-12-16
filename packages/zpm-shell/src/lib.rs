//! A portable shell, ported from the one shipped with Yarn Berry
//! (`@yarnpkg/shell`). It runs package scripts the same way on every platform,
//! without requiring a POSIX shell to be installed.

pub mod ast;
pub mod glob;
pub mod parser;
pub mod stringify;

mod braces;
mod builtins;
mod environment;
mod error;
mod interpreter;
mod io;
mod process;
mod redirections;
mod utils;

pub use environment::Environment;
pub use error::ShellError;
pub use interpreter::{execute, Builtin, BuiltinContext, ExecuteOptions, Interrupt, ShellState};
pub use io::{pipe, Handle};
pub use parser::{parse_shell, SyntaxError};
pub use process::{active_children, CommandContext, CommandFactory};
pub use stringify::stringify_shell_line;

/// Parses a shell line using the same glob detection as the interpreter.
pub fn parse(source: &str) -> Result<ast::ShellLine, SyntaxError> {
    parse_shell(source, &glob::is_glob_pattern)
}
