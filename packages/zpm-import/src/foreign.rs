use zpm_utils::Path;

use crate::{error::Error, importer::{ImportContext, LockfileImport}, npm, pnpm};

/// The package managers whose lockfiles we can import when the project
/// doesn't have a Yarn lockfile yet.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ForeignLockfileFormat {
    Npm,
    Pnpm,
}

impl ForeignLockfileFormat {
    pub fn tool_name(&self) -> &'static str {
        match self {
            ForeignLockfileFormat::Npm => "npm",
            ForeignLockfileFormat::Pnpm => "pnpm",
        }
    }
}

#[derive(Debug)]
pub struct ForeignLockfile {
    pub format: ForeignLockfileFormat,

    /// Location of the lockfile, relative to the project root.
    pub rel_path: &'static str,

    /// Whether the file is only a copy of the lockfile that the package
    /// manager keeps for itself; it's only used when no other lockfile is
    /// around.
    pub is_fallback: bool,
}

/// The lockfiles we can import, in order of precedence. A shrinkwrap takes
/// precedence over a `package-lock.json` (as it does for npm); a project
/// that has both a pnpm and an npm lockfile most likely moved from the
/// latter to the former (`pnpm import`), leaving it behind.
const FOREIGN_LOCKFILES: &[ForeignLockfile] = &[
    ForeignLockfile {format: ForeignLockfileFormat::Pnpm, rel_path: "pnpm-lock.yaml", is_fallback: false},
    ForeignLockfile {format: ForeignLockfileFormat::Npm, rel_path: "npm-shrinkwrap.json", is_fallback: false},
    ForeignLockfile {format: ForeignLockfileFormat::Npm, rel_path: "package-lock.json", is_fallback: false},

    // pnpm keeps a copy of the lockfile of the last install in its virtual
    // store, which is all we have when the project doesn't commit its own
    ForeignLockfile {format: ForeignLockfileFormat::Pnpm, rel_path: "node_modules/.pnpm/lock.yaml", is_fallback: true},
];

/// Returns the foreign lockfile to import from the given folder, along with
/// the other lockfiles that are ignored because of it.
pub fn find_foreign_lockfile(project_cwd: &Path) -> Option<(&'static ForeignLockfile, Vec<&'static ForeignLockfile>)> {
    let mut found = FOREIGN_LOCKFILES.iter()
        .filter(|candidate| project_cwd.with_join_str(candidate.rel_path).fs_is_file());

    let selected
        = found.next()?;

    let ignored = found
        .filter(|candidate| !candidate.is_fallback)
        .collect();

    Some((selected, ignored))
}

/// The outcome of reading a foreign lockfile.
#[derive(Debug)]
pub enum ForeignLockfileImport {
    Imported(LockfileImport),

    /// The lockfile couldn't be read (syntax error, unsupported version,
    /// ...); dependencies will be resolved again.
    Unreadable(Error),
}

/// Reads the content of a foreign lockfile. Only the errors of the registry
/// lookups are returned as errors; a lockfile that can't be read isn't one.
pub fn import_foreign_lockfile<E>(lockfile: &ForeignLockfile, data: &str, context: &ImportContext<'_, E>) -> Result<ForeignLockfileImport, E> {
    match lockfile.format {
        ForeignLockfileFormat::Npm => npm::import_npm_lockfile(data, lockfile.rel_path, context),
        ForeignLockfileFormat::Pnpm => pnpm::import_pnpm_lockfile(data, lockfile.rel_path, context),
    }
}

#[cfg(test)]
mod tests {
    use zpm_utils::Path;

    use super::find_foreign_lockfile;

    fn found_lockfiles(files: &[&str]) -> Option<(&'static str, Vec<&'static str>)> {
        let project_cwd
            = Path::temp_dir().unwrap();

        for file in files {
            let path
                = project_cwd.with_join_str(file);

            path.dirname().unwrap().fs_create_dir_all().unwrap();
            path.fs_write("").unwrap();
        }

        let found = find_foreign_lockfile(&project_cwd)
            .map(|(selected, ignored)| (selected.rel_path, ignored.iter().map(|lockfile| lockfile.rel_path).collect()));

        project_cwd.fs_rm().unwrap();

        found
    }

    #[test]
    fn finds_lockfiles_by_precedence() {
        assert_eq!(found_lockfiles(&[]), None);
        assert_eq!(found_lockfiles(&["yarn.lock"]), None);

        assert_eq!(found_lockfiles(&["package-lock.json"]), Some(("package-lock.json", vec![])));
        assert_eq!(found_lockfiles(&["package-lock.json", "npm-shrinkwrap.json"]), Some(("npm-shrinkwrap.json", vec!["package-lock.json"])));
        assert_eq!(found_lockfiles(&["package-lock.json", "pnpm-lock.yaml"]), Some(("pnpm-lock.yaml", vec!["package-lock.json"])));

        // The copy pnpm keeps in node_modules is only a fallback, which isn't
        // worth a warning when it's ignored
        assert_eq!(found_lockfiles(&["node_modules/.pnpm/lock.yaml"]), Some(("node_modules/.pnpm/lock.yaml", vec![])));
        assert_eq!(found_lockfiles(&["node_modules/.pnpm/lock.yaml", "pnpm-lock.yaml"]), Some(("pnpm-lock.yaml", vec![])));
        assert_eq!(found_lockfiles(&["node_modules/.pnpm/lock.yaml", "package-lock.json"]), Some(("package-lock.json", vec![])));
    }
}
