//! The files a workspace declares its dependencies in, and what the commands
//! editing them (`yarn add`, `yarn remove`, `yarn up`) do to them.

use crate::descriptor_loose::ResolveOptions;

pub mod package_json;

pub struct AddOptions {
    pub dev: bool,
    pub optional: bool,
    pub peer: bool,
    pub resolve_options: ResolveOptions,
}
