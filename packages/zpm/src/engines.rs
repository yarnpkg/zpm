//! The runtimes of the project, as declared by the `.node-version` and
//! `.python-version` files at its root (the files nvm, fnm, pyenv, uv, and
//! the likes read too).
//!
//! Each of them adds the matching builtin package (`@yarnpkg/node`,
//! `@yarnpkg/python`) to the dependencies of the root workspace, whose
//! binaries are then exposed to every package of the project (cf
//! `Project::engine_binaries`). They're also lazy by default (cf the `lazy`
//! module), and the Python one is the Python version of the islands that
//! don't set their own.
//!
//! An island can have its own version files, in the folders of its
//! workspaces; they override the ones of the project for that island (cf
//! `Project::island_engines`).

use serde::{Deserialize, Serialize};
use zpm_primitives::{BuiltinRange, Descriptor, Ident};
use zpm_utils::{FromFileString, IoResultExt, Path};

use crate::error::Error;

pub const NODE_VERSION_FILE: &str = ".node-version";
pub const PYTHON_VERSION_FILE: &str = ".python-version";

pub const NODE_IDENT: &str = "@yarnpkg/node";
pub const PYTHON_IDENT: &str = "@yarnpkg/python";

/// A version file whose content isn't a version Yarn can use (`lts/*`,
/// `system`, `pypy3.10`, ...). It's ignored, since other tools may support
/// it; installs say so.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct IgnoredVersionFile {
    /// The path of the file, relative to the project
    pub path: Path,
    pub content: String,
}

/// The engines of the project. They're also stored in the lockfile, since
/// they affect the dependencies of the root workspace without its manifest
/// saying so (cf `LockfileProject`).
#[derive(Clone, Debug, Default, PartialEq, Eq, Deserialize, Serialize)]
pub struct Engines {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub node: Option<zpm_semver::Range>,

    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub python: Option<zpm_semver::Range>,
}

impl Engines {
    /// Reads the version files at the root of the project, along with the
    /// ones that had to be ignored.
    pub fn load(project_cwd: &Path) -> Result<(Engines, Vec<IgnoredVersionFile>), Error> {
        let mut ignored
            = Vec::new();

        let engines = Engines {
            node: read_version_file(project_cwd, &Path::new(), NODE_VERSION_FILE, &mut ignored)?,
            python: read_version_file(project_cwd, &Path::new(), PYTHON_VERSION_FILE, &mut ignored)?,
        };

        Ok((engines, ignored))
    }

    /// Reads the version files of an island, which can be in the folder of
    /// any of its workspaces (given relative to the project). An island has
    /// a single version of each engine, so they must all agree.
    pub fn load_island(project_cwd: &Path, island_id: &str, workspace_folders: &[Path]) -> Result<(Engines, Vec<IgnoredVersionFile>), Error> {
        let mut ignored
            = Vec::new();

        let mut engines
            = Engines::default();

        let mut sources: [Option<Path>; 2]
            = [None, None];

        for folder in workspace_folders {
            let found = [
                read_version_file(project_cwd, folder, NODE_VERSION_FILE, &mut ignored)?,
                read_version_file(project_cwd, folder, PYTHON_VERSION_FILE, &mut ignored)?,
            ];

            for (index, range) in found.into_iter().enumerate() {
                let Some(range) = range else {
                    continue;
                };

                let (field, file_name) = match index {
                    0 => (&mut engines.node, NODE_VERSION_FILE),
                    _ => (&mut engines.python, PYTHON_VERSION_FILE),
                };

                match field {
                    Some(existing) if *existing != range => {
                        return Err(Error::ConflictingIslandEngines {
                            island: island_id.to_string(),
                            first: sources[index].clone().unwrap().with_join_str(file_name),
                            second: folder.with_join_str(file_name),
                        });
                    },

                    Some(_) => {},

                    None => {
                        *field = Some(range);
                        sources[index] = Some(folder.clone());
                    },
                }
            }
        }

        Ok((engines, ignored))
    }

    /// These engines, with those of `overrides` taking precedence.
    pub fn overridden_by(&self, overrides: &Engines) -> Engines {
        Engines {
            node: overrides.node.clone().or_else(|| self.node.clone()),
            python: overrides.python.clone().or_else(|| self.python.clone()),
        }
    }

    pub fn is_empty(&self) -> bool {
        self.node.is_none() && self.python.is_none()
    }

    /// The builtin packages providing the engines, along with the ranges
    /// they must satisfy.
    pub fn descriptors(&self) -> Vec<Descriptor> {
        [(NODE_IDENT, &self.node), (PYTHON_IDENT, &self.python)].into_iter()
            .filter_map(|(name, range)| {
                let range
                    = range.as_ref()?;

                Some(Descriptor::new(Ident::new(name), BuiltinRange {range: range.clone()}.into()))
            })
            .collect()
    }
}

fn read_version_file(project_cwd: &Path, folder: &Path, file_name: &'static str, ignored: &mut Vec<IgnoredVersionFile>) -> Result<Option<zpm_semver::Range>, Error> {
    let rel_path
        = folder.with_join_str(file_name);

    // Most projects don't have them; checking first avoids building (and
    // capturing the backtrace of) an error for each missing file
    let Some(path) = project_cwd.with_join(&rel_path).if_exists() else {
        return Ok(None);
    };

    let Some(content) = path.fs_read_text().ok_missing()? else {
        return Ok(None);
    };

    let range
        = parse_version_file(&content);

    if range.is_none() && !content.trim().is_empty() {
        ignored.push(IgnoredVersionFile {
            path: rel_path,
            content: content.trim().to_string(),
        });
    }

    Ok(range)
}

/// Reads the version of a version file: its first line that isn't empty or
/// a comment (pyenv lists several versions, the first one being the main
/// one), without the prefixes other tools accept (`v24`, `cpython-3.12`).
fn parse_version_file(content: &str) -> Option<zpm_semver::Range> {
    let line = content.lines()
        .map(|line| line.trim())
        .find(|line| !line.is_empty() && !line.starts_with('#'))?;

    let version = line.strip_prefix('v')
        .or_else(|| line.strip_prefix("cpython-"))
        .or_else(|| line.strip_prefix("cpython@"))
        .unwrap_or(line);

    zpm_semver::Range::from_file_string(version).ok()
}

#[cfg(test)]
mod tests {
    use zpm_utils::ToFileString;

    use super::parse_version_file;

    fn parse(content: &str) -> Option<String> {
        parse_version_file(content).map(|range| range.to_file_string())
    }

    #[test]
    fn reads_versions_and_ranges() {
        assert_eq!(parse("24\n"), Some("24".to_string()));
        assert_eq!(parse("24.11.1"), Some("24.11.1".to_string()));
        assert_eq!(parse("v22.3.0\n"), Some("22.3.0".to_string()));
        assert_eq!(parse("3.12\n"), Some("3.12".to_string()));
        assert_eq!(parse("cpython-3.12.7\n"), Some("3.12.7".to_string()));
        assert_eq!(parse("^24.0.0"), Some("^24.0.0".to_string()));
    }

    #[test]
    fn reads_the_first_version() {
        assert_eq!(parse("# The version of the project\n\n3.13\n3.12\n"), Some("3.13".to_string()));
    }

    #[test]
    fn ignores_what_isnt_a_version() {
        assert_eq!(parse("lts/*\n"), None);
        assert_eq!(parse("system\n"), None);
        assert_eq!(parse("pypy3.10\n"), None);
        assert_eq!(parse(""), None);
    }
}
