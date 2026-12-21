// Shell profiles are only updated on Unix; on Windows, the installer adds the
// bin directory to the user PATH instead.
#![cfg(unix)]

use assert_cmd::prelude::*; // Add methods on commands
use zpm_utils::{Path, ToFileString}; // Used for writing assertions
use std::process::Command; // Run programs

struct TestEnv {
    cmd: Command,
    tmp_dir: Path,
}

fn init_test_env() -> TestEnv {
    let cmd
        = Command::cargo_bin("yarn")
            .expect("Failed to get yarn command");

    let tmp_dir
        = Path::temp_dir()
            .expect("Failed to create temp dir");

    TestEnv {
        cmd,
        tmp_dir,
    }
}

#[test]
fn empty_profile_file() -> Result<(), Box<dyn std::error::Error>> {
    let TestEnv {
        mut cmd,
        tmp_dir,
    } = init_test_env();

    cmd.args(vec!["switch", "postinstall", "--home-dir", tmp_dir.as_str()]);
    cmd.env("SHELL", "/bin/bash");

    cmd.assert()
        .success();

    let bashrc_content = tmp_dir
        .with_join_str(".bashrc")
        .fs_read_text_prealloc()
        .expect("Failed to read .bashrc");

    assert_eq!(bashrc_content, format!("# Added by Yarn Switch\nsource \"{}/.yarn/switch/env\"\n", tmp_dir.to_file_string()));

    Ok(())
}

#[test]
fn profile_file_with_existing_path() -> Result<(), Box<dyn std::error::Error>> {
    let TestEnv {
        mut cmd,
        tmp_dir,
    } = init_test_env();

    tmp_dir
        .with_join_str(".bashrc")
        .fs_write_text("# Hello world!\n")
        .expect("Failed to write .bashrc");

    cmd.args(vec!["switch", "postinstall", "--home-dir", tmp_dir.as_str()]);
    cmd.env("SHELL", "/bin/bash");

    cmd.assert()
        .success();

    let bashrc_content = tmp_dir
        .with_join_str(".bashrc")
        .fs_read_text_prealloc()
        .expect("Failed to read .bashrc");

    assert_eq!(bashrc_content, format!("# Hello world!\n\n# Added by Yarn Switch\nsource \"{}/.yarn/switch/env\"\n", tmp_dir.to_file_string()));

    Ok(())
}

#[test]
fn profile_file_with_duplicate_path() -> Result<(), Box<dyn std::error::Error>> {
    let TestEnv {
        mut cmd,
        tmp_dir,
    } = init_test_env();

    let initial_profile_content
        = format!(". \"{}/.yarn/switch/env\"\n", tmp_dir.to_file_string());

    tmp_dir
        .with_join_str(".profile")
        .fs_write_text(&initial_profile_content)
        .expect("Failed to write .profile");

    cmd.args(vec!["switch", "postinstall", "--home-dir", tmp_dir.as_str()]);
    cmd.env("SHELL", "/bin/bash");

    cmd.assert()
        .success();

    let profile_content = tmp_dir
        .with_join_str(".profile")
        .fs_read_text_prealloc()
        .expect("Failed to read .profile");

    assert_eq!(profile_content, initial_profile_content);

    Ok(())
}

fn completion_script(shell: &str) -> String {
    let output = Command::cargo_bin("yarn")
        .expect("Failed to get yarn command")
        .args(vec!["--clipanion-completion-script", "--shell", shell])
        .output()
        .expect("Failed to generate the completion script");

    // The command prints the script followed by an extra newline
    let script
        = String::from_utf8(output.stdout).expect("Invalid completion script");

    script.strip_suffix('\n').unwrap_or(&script).to_string()
}

#[test]
fn completion_scripts() -> Result<(), Box<dyn std::error::Error>> {
    let TestEnv {
        mut cmd,
        tmp_dir,
    } = init_test_env();

    cmd.args(vec!["switch", "postinstall", "--home-dir", tmp_dir.as_str()]);
    cmd.env("SHELL", "/bin/bash");

    cmd.assert()
        .success();

    for shell in ["bash", "zsh", "fish"] {
        let script = tmp_dir
            .with_join_str(format!(".yarn/switch/completions/yarn.{shell}"))
            .fs_read_text_prealloc()
            .expect("Failed to read the completion script");

        assert_eq!(script, completion_script(shell), "{shell} completion script");
    }

    let env_content = tmp_dir
        .with_join_str(".yarn/switch/env")
        .fs_read_text_prealloc()
        .expect("Failed to read env");

    assert!(env_content.contains(&format!("  . \"{}/.yarn/switch/completions/yarn.bash\"\n", tmp_dir.to_file_string())));
    assert!(env_content.contains(&format!("  . \"{}/.yarn/switch/completions/yarn.zsh\"\n", tmp_dir.to_file_string())));

    let fish_env_content = tmp_dir
        .with_join_str(".yarn/switch/env.fish")
        .fs_read_text_prealloc()
        .expect("Failed to read env.fish");

    assert!(fish_env_content.contains(&format!("    set -gp fish_complete_path \"{}/.yarn/switch/completions\"\n", tmp_dir.to_file_string())));
    assert!(fish_env_content.contains("set -gx _YARN_COMPLETIONS 1\n"));

    Ok(())
}

#[test]
fn env_file_is_posix() -> Result<(), Box<dyn std::error::Error>> {
    let TestEnv {
        mut cmd,
        tmp_dir,
    } = init_test_env();

    cmd.args(vec!["switch", "postinstall", "--home-dir", tmp_dir.as_str()]);
    cmd.env("SHELL", "/bin/bash");

    cmd.assert()
        .success();

    // The env file may be sourced from a `.profile`, which POSIX shells abort
    // on syntax errors; the completion scripts mustn't be parsed there
    let env_file
        = tmp_dir.with_join_str(".yarn/switch/env");

    Command::new("sh")
        .args(vec!["-c", ". \"$1\" && echo ok", "sh", env_file.as_str()])
        .assert()
        .success()
        .stdout("ok\n")
        .stderr("");

    Ok(())
}
