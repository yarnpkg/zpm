use std::str::FromStr;
use std::process::Command;

use clipanion::cli;
use clipanion::core::{completion_env_var, generate_completion_script, Shell};
use zpm_parsers::{Document, JsonDocument};
use zpm_utils::{DataType, FromFileString, Note, IoResultExt, Path, ToFileString, ToHumanString, PATH_LIST_SEPARATOR};

use crate::errors::Error;

struct ShellProfile {
    name: String,
    force: bool,

    rc_file: Path,
    rc_line: String,

    env_file: Path,
    env_content: String,
}

// Sourced by both Bash and Zsh, but possibly also by other POSIX shells (from a
// `.profile`, for instance), which abort on syntax they don't support; the
// completion scripts thus live in separate files that only the shell they're
// written for reads. They need the shell's completion system to be loaded
// first, otherwise Bash would error on each completion attempt and Zsh would
// error on startup.
fn posix_env_script(bin_dir: &str, bash_completion_file: &str, zsh_completion_file: &str) -> String {
    format!(r#"export PATH="{bin_dir}:$PATH"

if [ -n "${{BASH_VERSION-}}" ] && command -v _init_completion >/dev/null 2>&1; then
  . "{bash_completion_file}"
elif [ -n "${{ZSH_VERSION-}}" ] && command -v compdef >/dev/null 2>&1; then
  . "{zsh_completion_file}"
fi
"#)
}

// Fish autoloads completions from the first folder of `fish_complete_path`
// that has a file for the command; ours must come first so that it takes
// precedence over the Yarn completions shipped with Fish. The variable that
// tells Yarn that completions are enabled is set here, since the completion
// script would only set it once loaded.
fn fish_env_script(bin_dir: &str, completions_dir: &str, completion_env_var: &str) -> String {
    format!(r#"set -x PATH "{bin_dir}:$PATH"

if not contains -- "{completions_dir}" $fish_complete_path
    set -gp fish_complete_path "{completions_dir}"
end

set -gx {completion_env_var} 1
"#)
}

/// Finish installing Yarn Switch
///
/// This command updates shell profile files so the installed Yarn Switch binary is available on `PATH`, and sets up the shell completions for
/// Bash, Zsh, and Fish.
///
#[cli::command]
#[cli::path("switch", "postinstall")]
#[derive(Debug)]
pub struct PostinstallCommand {
    /// Home directory whose shell profile files should be updated
    #[cli::option("-H,--home-dir")]
    home_dir: Option<Path>,
}

impl PostinstallCommand {
    pub async fn execute(&self) {
        let bin_dir = Path::current_exe()
            .ok()
            .and_then(|p| p.dirname());

        let Some(bin_dir) = bin_dir else {
            return;
        };

        println!(
            "Yarn Switch {} was successfully installed into {}",
            DataType::Code.colorize(self.cli_environment.info.version.as_str()),
            DataType::Path.colorize(&bin_dir.to_native_string())
        );

        let Some(home) = self.home_dir.clone().or_else(|| Path::home_dir().unwrap_or_default()) else {
            return;
        };

        // On Windows the bin directory is added to the user's PATH by the
        // PowerShell installer, which covers every shell (Git Bash included,
        // which wouldn't understand a `C:/...` entry in a POSIX profile).
        if !cfg!(windows) {
            self.update_shell_profiles(&home, &bin_dir);
        }

        self.install_github_path(&bin_dir);
        self.check_volta_interference(&bin_dir);
    }

    fn check_has_binary(&self, binary: &str) -> bool {
        Command::new(binary)
            .arg("--version")
            .output()
            .map_or(false, |output| output.status.success())
    }

    fn update_shell_profiles(&self, home: &Path, bin_dir: &Path) {
        let binary_name
            = &self.cli_environment.info.binary_name;

        let switch_dir
            = home.with_join_str(".yarn/switch");
        let completions_dir
            = switch_dir.with_join_str("completions");

        let bash_completion_file
            = completions_dir.with_join_str(format!("{binary_name}.bash"));
        let zsh_completion_file
            = completions_dir.with_join_str(format!("{binary_name}.zsh"));
        let fish_completion_file
            = completions_dir.with_join_str(format!("{binary_name}.fish"));

        self.write_completions(&completions_dir, &[
            (Shell::Bash, &bash_completion_file),
            (Shell::Zsh, &zsh_completion_file),
            (Shell::Fish, &fish_completion_file),
        ]);

        let posix_env_file
            = switch_dir.with_join_str("env");
        let posix_env_content
            = posix_env_script(&bin_dir.to_file_string(), &bash_completion_file.to_file_string(), &zsh_completion_file.to_file_string());

        let fish_env_file
            = switch_dir.with_join_str("env.fish");
        let fish_env_content
            = fish_env_script(&bin_dir.to_file_string(), &completions_dir.to_file_string(), &completion_env_var(binary_name));

        let profiles = vec![
            ShellProfile {
                name: "Bash".to_string(),
                force: self.check_has_binary("bash"),
                rc_file: home.with_join_str(".bashrc"),
                rc_line: format!("source \"{}\"\n", posix_env_file.to_file_string()),
                env_file: posix_env_file.clone(),
                env_content: posix_env_content.clone(),
            },
            ShellProfile {
                name: "Zsh".to_string(),
                force: self.check_has_binary("zsh"),
                rc_file: home.with_join_str(".zshrc"),
                rc_line: format!("source \"{}\"\n", posix_env_file.to_file_string()),
                env_file: posix_env_file,
                env_content: posix_env_content,
            },
            ShellProfile {
                name: "Fish".to_string(),
                force: self.check_has_binary("fish"),
                rc_file: home.with_join_str(".config/fish/config.fish"),
                rc_line: format!("source \"{}\"\n", fish_env_file.to_file_string()),
                env_file: fish_env_file,
                env_content: fish_env_content,
            },
        ];

        for profile in profiles {
            self.write_profile(&bin_dir, &profile);
        }
    }

    fn write_completions(&self, completions_dir: &Path, completion_files: &[(Shell, &Path)]) {
        let binary_name
            = &self.cli_environment.info.binary_name;

        for (shell, completion_file) in completion_files {
            let completion_script
                = generate_completion_script(*shell, binary_name);

            if self.write_file(completion_file, &completion_script).is_err() {
                Note::Warning(format!("
                    We failed to write the shell completion scripts into {}.
                    You can still generate them by running {}.
                ", completions_dir.to_print_string(), DataType::Code.colorize(&format!("{binary_name} --clipanion-completion-script")))).print();

                return;
            }
        }
    }

    fn write_profile(&self, bin_dir: &Path, profile: &ShellProfile) {
        let profile_content = profile.rc_file
            .fs_read_text_prealloc()
            .ok_missing();

        if let Ok(maybe_profile_content) = profile_content {
            if maybe_profile_content.is_none() && !profile.force {
                return;
            }

            let profile_content
                = maybe_profile_content.unwrap_or_default();

            if self.write_file(&profile.env_file, &profile.env_content).is_err() {
                Note::Warning(format!("
                    We failed to update the environment file referencing the Yarn Switch binary.
                    You may need to manually add the following folder to your PATH:
                    {}
                ", bin_dir.to_print_string())).print();

                return;
            }

            if self.write_rc(&profile.rc_file, profile_content, &profile.rc_line).is_ok() {
                return;
            }
        }

        Note::Warning(format!("
            We failed to update the profile file to load the Yarn Switch environment.
            You may need to manually add the following line to your {} profile:
            {}
        ", profile.name, DataType::Code.colorize(&profile.rc_line))).print();
    }

    fn write_file(&self, file: &Path, content: &str) -> Result<(), Error> {
        file
            .fs_create_parent()?
            .fs_write_text(content)?;

        Ok(())
    }

    fn write_rc(&self, rc_file: &Path, mut rc_content: String, rc_line: &str) -> Result<(), Error> {
        if rc_content.contains(&rc_line) {
            return Ok(());
        }

        if !rc_content.is_empty() && !rc_content.ends_with('\n') {
            rc_content.push('\n');
        }

        if !rc_content.is_empty() {
            rc_content.push('\n');
        }

        rc_content
            .push_str("# Added by Yarn Switch\n");
        rc_content
            .push_str(&rc_line);

        rc_file
            .fs_create_parent()?
            .fs_write_text(&rc_content)?;

        Ok(())
    }

    fn install_github_path(&self, bin_dir: &Path) -> bool {
        let Ok(github_path) = std::env::var("GITHUB_PATH") else {
            return false;
        };

        let github_path_file
            = Path::from_str(&github_path).unwrap();

        let github_path_file_write_result = github_path_file
            .fs_append_text(format!("{}\n", bin_dir.to_native_string()));

        if github_path_file_write_result.is_err() {
            Note::Warning(format!("
                We failed to add the bin directory into your GITHUB_PATH.
                You will need to manually add a similar command to your workflow:
                {}
            ", DataType::Code.colorize(&format!("echo \"{}\" >> $GITHUB_PATH", bin_dir.to_home_string())))).print();

            // Even if we failed to write the bin directory into the GITHUB_PATH file,
            // we still return true since we detected that the user is running this
            // command from within a GitHub Action and it wouldn't make sense to try
            // and add the bin directory into the shell profiles.
            return true;
        }

        Note::Info(format!("
            You seem to be running this command from within a GitHub Action.
            We automatically added the bin directory to your GITHUB_PATH file.
        ")).print();

        return true;
    }

    fn check_volta_interference(&self, bin_dir: &Path) {
        let path
            = format!("{}{}{}", bin_dir.to_native_string(), PATH_LIST_SEPARATOR, std::env::var("PATH").unwrap_or_default());

        let output = Command::new("node")
            .env("PATH", path)
            .arg("-p")
            .arg("process.env.PATH")
            .output();

        let Ok(output) = output else {
            return;
        };

        if !output.status.success() {
            return;
        }

        let Ok(path_output) = String::from_utf8(output.stdout) else {
            return;
        };

        let volta_yarn_path = path_output
            .split(PATH_LIST_SEPARATOR)
            .find(|entry| entry.replace('\\', "/").contains("/tools/image/yarn/"));

        if let Some(volta_yarn_path) = volta_yarn_path {
            Note::Warning(format!("
                Volta appears to be injecting paths that shadow our own shims in Node.js subprocesses.
                We're going to remove the yarn field from Volta's platform.json file to workaround this issue.
                See {url} for more information.
            ", url = DataType::Url.colorize("https://github.com/volta-cli/volta/issues/2053"))).print();

            if let Err(err) = self.apply_volta_workaround(volta_yarn_path) {
                println!("          Failed to apply workaround: {err}");
            }
        }
    }

    fn apply_volta_workaround(&self, volta_yarn_path: &str) -> Result<(), Error> {
        let volta_yarn_path
            = Path::from_file_string(volta_yarn_path)?;

        let volta_platform_path = volta_yarn_path
            .with_join_str("../../../../user/platform.json");

        let mut volta_platform_content = volta_platform_path
            .fs_read_prealloc()?;

        if volta_platform_content.is_empty() {
            volta_platform_content = "{}".as_bytes().to_vec();
        }

        let mut document
            = JsonDocument::new(volta_platform_content)?;

        document.set_path(
            &vec!["yarn".to_string()].into(),
            zpm_parsers::Value::Undefined,
        )?;

        volta_platform_path
            .fs_write(&document.input)?;

        Ok(())
    }
}
