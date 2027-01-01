use zpm_utils::{IoResultExt, Path};

use crate::{
    error::Error,
    install::InstallResult,
    project::{Project, RunInstallOptions},
};

/**
 * Manifest edits made by a command that then runs an install (`yarn add`,
 * `yarn up`, `yarn remove`, ...). The same goes for the other files such a
 * command edits to change what the project depends on, like the workspace
 * profiles and the catalogs of the configuration file.
 *
 * The install is what tells whether the edits are valid: a range may not
 * resolve, a repository may be blocked, the lockfile may be immutable. The
 * edits are thus only kept once the install wrote a lockfile that matches
 * them. In any other case (the install failed earlier, or the command
 * returned before running it) the manifests get their original content
 * back, so that a failed command doesn't leave the project in a state where
 * every subsequent install fails as well.
 *
 * An install that fails after writing the lockfile (a build script that
 * errors, a constraint that isn't met) keeps the edits: the lockfile and the
 * install state describe the edited manifests at this point, and the failure
 * is the one `yarn install` would report for that project.
 */
#[derive(Default)]
pub struct ManifestUpdate {
    /// None for the files that didn't exist.
    originals: Vec<(Path, Option<Vec<u8>>)>,
    keep: bool,
}

impl ManifestUpdate {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn write(&mut self, manifest_path: &Path, content: &[u8]) -> Result<(), Error> {
        let is_tracked = self.originals.iter()
            .any(|(path, _)| path == manifest_path);

        if !is_tracked {
            self.originals.push((manifest_path.clone(), manifest_path.fs_read().ok_missing()?));
        }

        manifest_path
            .fs_change(content, false)?;

        Ok(())
    }

    /**
     * Run the install for a project loaded after the manifests were written.
     */
    pub async fn install(mut self, project: &mut Project, options: RunInstallOptions) -> Result<InstallResult, Error> {
        let install_result
            = project.run_install(options).await;

        self.keep
            = install_result.is_ok() || project.lockfile_written;

        install_result
    }
}

impl Drop for ManifestUpdate {
    fn drop(&mut self) {
        if self.keep {
            return;
        }

        // We're already on an error path; a manifest that can't be restored
        // must not hide the error that brought us here.
        for (manifest_path, original_content) in &self.originals {
            let _ = match original_content {
                Some(original_content) => manifest_path.fs_change(original_content, false).map(|_| ()),
                None => manifest_path.fs_rm_file().map(|_| ()),
            };
        }
    }
}

#[cfg(test)]
mod tests {
    use zpm_utils::Path;

    use super::ManifestUpdate;

    #[test]
    fn restores_every_manifest_when_dropped_without_a_successful_install() {
        let temp_dir
            = Path::temp_dir().unwrap();

        let first_path
            = temp_dir.with_join_str("first.json");
        let second_path
            = temp_dir.with_join_str("second.json");

        first_path.fs_write_text("{\"name\": \"first\"}\n").unwrap();
        second_path.fs_write_text("{\"name\": \"second\"}\n").unwrap();

        let mut manifest_update
            = ManifestUpdate::new();

        manifest_update.write(&first_path, b"{}\n").unwrap();
        manifest_update.write(&second_path, b"{}\n").unwrap();

        // A second write to the same manifest must not replace its original content
        manifest_update.write(&first_path, b"[]\n").unwrap();

        assert_eq!(first_path.fs_read_text().unwrap(), "[]\n");
        assert_eq!(second_path.fs_read_text().unwrap(), "{}\n");

        drop(manifest_update);

        assert_eq!(first_path.fs_read_text().unwrap(), "{\"name\": \"first\"}\n");
        assert_eq!(second_path.fs_read_text().unwrap(), "{\"name\": \"second\"}\n");
    }

    #[test]
    fn keeps_the_manifests_once_marked_as_kept() {
        let temp_dir
            = Path::temp_dir().unwrap();

        let manifest_path
            = temp_dir.with_join_str("package.json");

        manifest_path.fs_write_text("{\"name\": \"first\"}\n").unwrap();

        let mut manifest_update
            = ManifestUpdate::new();

        manifest_update.write(&manifest_path, b"{}\n").unwrap();
        manifest_update.keep = true;

        drop(manifest_update);

        assert_eq!(manifest_path.fs_read_text().unwrap(), "{}\n");
    }
}
