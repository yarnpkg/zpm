use std::process::ExitStatus;

use clipanion::cli;
use zpm_primitives::Locator;
use zpm_utils::{FromFileString, Path};

use crate::{error::Error, project::Project, script::{Binary, BinaryKind}};

/// Run a binary of a lazy package, downloading the package first if needed
///
/// The binaries of lazy packages (cf `dependenciesMeta.<name>.lazy`) call this command until their package is downloaded. It downloads and
/// extracts the package without running an install, then runs the binary with the arguments it received, in the current folder and
/// environment.
#[cli::command(proxy)]
#[cli::path("debug", "run-lazy-binary")]
pub struct RunLazyBinary {
    /// Folder of the project the binary belongs to
    project_cwd: String,

    /// Locator of the lazy package
    locator: String,

    /// Name of the binary
    name: String,

    /// Arguments to pass to the binary
    args: Vec<String>,
}

fn default_binary_command(path: &Path) -> std::process::Command {
    // Windows ignores shebangs, so we must spawn the interpreter ourselves
    #[cfg(windows)]
    if let Some((program, interpreter_args)) = crate::shims::get_windows_interpreter(path) {
        let mut command
            = std::process::Command::new(program);

        command.args(interpreter_args);
        command.arg(zpm_utils::ToFileString::to_file_string(path));

        return command;
    }

    std::process::Command::new(path.to_path_buf())
}

impl RunLazyBinary {
    pub async fn execute(&self) -> Result<ExitStatus, Error> {
        let project_cwd
            = Path::from_file_string(&self.project_cwd)?;

        let mut project
            = Project::new(Some(project_cwd.clone())).await?;

        project
            .import_install_state()?;

        let locator
            = Locator::from_file_string(&self.locator)?;

        let binary = project.ensure_binary(Binary::Lazy {
            project_cwd,
            locator: locator.clone(),
            name: self.name.clone(),
        }).await?;

        let Binary::Path {path, kind} = binary else {
            return Err(Error::LazyBinaryNotFound(locator, self.name.clone()));
        };

        // The binary runs in the environment it was called from; only the
        // program changes
        let mut command = match kind {
            BinaryKind::Node => {
                let mut command
                    = std::process::Command::new("node");

                command.arg(path.to_path_buf());
                command
            },

            BinaryKind::Default => {
                default_binary_command(&path)
            },
        };

        command.args(&self.args);

        #[cfg(unix)]
        {
            use std::os::unix::process::CommandExt;

            let error
                = command.exec();

            Err(error.into())
        }

        #[cfg(not(unix))]
        {
            let status
                = command.status()?;

            Ok(status)
        }
    }
}
