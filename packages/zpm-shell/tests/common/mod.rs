#![allow(dead_code)]

use std::io::Read;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicUsize, Ordering};

use zpm_shell::{BuiltinContext, Environment, ExecuteOptions, Handle, ShellError};

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Output {
    pub exit_code: i32,
    pub stdout: String,
    pub stderr: String,
}

pub struct TempDir {
    path: PathBuf,
}

impl TempDir {
    pub fn new() -> Self {
        static COUNTER: AtomicUsize = AtomicUsize::new(0);

        let path = std::env::temp_dir().join(format!("zpm-shell-test-{}-{}", std::process::id(), COUNTER.fetch_add(1, Ordering::Relaxed)));
        std::fs::create_dir_all(&path).unwrap();

        TempDir {path: path.canonicalize().unwrap()}
    }

    pub fn path(&self) -> &Path {
        &self.path
    }

    pub fn join(&self, path: &str) -> PathBuf {
        self.path.join(path)
    }

    /// The path, as it must be written in a shell command
    pub fn arg(&self, path: &str) -> String {
        self.path.join(path).to_string_lossy().replace('\\', "/")
    }

    pub fn write(&self, path: &str, content: impl AsRef<[u8]>) {
        let path = self.path.join(path);
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(path, content).unwrap();
    }

    pub fn mkdir(&self, path: &str) {
        std::fs::create_dir_all(self.path.join(path)).unwrap();
    }

    pub fn read(&self, path: &str) -> String {
        std::fs::read_to_string(self.path.join(path)).unwrap()
    }
}

impl Drop for TempDir {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.path);
    }
}

fn read_stdin(context: &BuiltinContext) -> String {
    String::from_utf8_lossy(&context.stdin.read_to_end().unwrap()).into_owned()
}

pub struct Run {
    command: String,
    args: Vec<String>,
    cwd: Option<PathBuf>,
    env: Option<Environment>,
    variables: Vec<(String, String)>,
    stdin: Option<Vec<u8>>,
    tty: bool,
    configure: Vec<Box<dyn FnOnce(ExecuteOptions) -> ExecuteOptions>>,
}

pub fn sh(command: impl Into<String>) -> Run {
    Run {
        command: command.into(),
        args: Vec::new(),
        cwd: None,
        env: None,
        variables: Vec::new(),
        stdin: None,
        tty: false,
        configure: Vec::new(),
    }
}

impl Run {
    pub fn args(mut self, args: &[&str]) -> Self {
        self.args = args.iter().map(|arg| arg.to_string()).collect();
        self
    }

    pub fn cwd(mut self, cwd: impl AsRef<Path>) -> Self {
        self.cwd = Some(cwd.as_ref().to_path_buf());
        self
    }

    pub fn env(mut self, env: &[(&str, &str)]) -> Self {
        self.env = Some(env.iter().map(|(name, value)| (name.to_string(), value.to_string())).collect());
        self
    }

    pub fn variables(mut self, variables: &[(&str, &str)]) -> Self {
        self.variables = variables.iter().map(|(name, value)| (name.to_string(), value.to_string())).collect();
        self
    }

    pub fn stdin(mut self, stdin: impl AsRef<[u8]>) -> Self {
        self.stdin = Some(stdin.as_ref().to_vec());
        self
    }

    pub fn tty(mut self) -> Self {
        self.tty = true;
        self
    }

    pub fn configure(mut self, f: impl FnOnce(ExecuteOptions) -> ExecuteOptions + 'static) -> Self {
        self.configure.push(Box::new(f));
        self
    }

    pub fn run(self) -> Result<Output, ShellError> {
        let (stdout_reader, stdout_writer) = zpm_shell::pipe().unwrap();
        let (stderr_reader, stderr_writer) = zpm_shell::pipe().unwrap();

        let stdout_collector = std::thread::spawn(move || stdout_reader.read_to_end().unwrap());
        let stderr_collector = std::thread::spawn(move || stderr_reader.read_to_end().unwrap());

        let mut stdin_feeder = None;

        let stdin = match self.stdin {
            Some(content) => {
                let (reader, writer) = zpm_shell::pipe().unwrap();

                stdin_feeder = Some(std::thread::spawn(move || {
                    let _ = writer.write_all(&content);
                }));

                reader
            },

            None => Handle::Null,
        };

        let mut options = ExecuteOptions::new(self.cwd.unwrap_or_else(|| std::env::current_dir().unwrap()))
            .with_stdin(stdin)
            .with_stdout(stdout_writer.with_tty(self.tty))
            .with_stderr(stderr_writer.with_tty(self.tty))
            .with_builtin("test-builtin", |_args, context| {
                let content = read_stdin(context);
                let mut output = String::new();

                for (index, c) in content.trim().chars().enumerate() {
                    if index % 2 == 0 {
                        output.push(c);
                    }
                }

                let _ = context.stdout.write_str(&format!("{}\n", output));
                Ok(0)
            })
            .with_builtin("echo-arguments", |args, context| {
                for arg in args {
                    let _ = context.stdout.write_str(&format!("{:?}\n", arg));
                }

                Ok(0)
            })
            .with_builtin("echo-stdin", |_args, context| {
                let content = read_stdin(context);
                let _ = context.stdout.write_str(&format!("{}\n", content.trim()));
                Ok(0)
            });

        if let Some(env) = self.env {
            options = options.with_env(env);
        }

        for (name, value) in self.variables {
            options = options.with_variable(name, value);
        }

        for configure in self.configure {
            options = configure(options);
        }

        let result = zpm_shell::execute(&self.command, &self.args, options);

        let stdout = stdout_collector.join().unwrap();
        let stderr = stderr_collector.join().unwrap();

        if let Some(feeder) = stdin_feeder {
            feeder.join().unwrap();
        }

        result.map(|exit_code| Output {
            exit_code,
            stdout: String::from_utf8_lossy(&stdout).into_owned(),
            stderr: String::from_utf8_lossy(&stderr).into_owned(),
        })
    }

    #[track_caller]
    pub fn output(self) -> Output {
        let command = self.command.clone();

        match self.run() {
            Ok(output) => output,
            Err(error) => panic!("Expected {:?} to succeed, got {:?}", command, error),
        }
    }

    #[track_caller]
    pub fn expect(self, exit_code: i32, stdout: &str, stderr: &str) {
        let command = self.command.clone();
        let output = self.output();

        assert_eq!(output, Output {
            exit_code,
            stdout: stdout.to_string(),
            stderr: stderr.to_string(),
        }, "while running {:?}", command);
    }

    #[track_caller]
    pub fn expect_stdout(self, stdout: &str) {
        self.expect(0, stdout, "");
    }

    #[track_caller]
    pub fn expect_fatal(self, message: &str) {
        let command = self.command.clone();

        match self.run() {
            Err(ShellError::Fatal(error)) => assert!(error.contains(message), "Expected {:?} to fail with {:?}, got {:?}", command, message, error),
            other => panic!("Expected {:?} to fail with {:?}, got {:?}", command, message, other),
        }
    }
}

/// Reads a whole file, for tests that compare binary content
pub fn read_bytes(path: &Path) -> Vec<u8> {
    let mut content = Vec::new();
    std::fs::File::open(path).unwrap().read_to_end(&mut content).unwrap();
    content
}

pub fn strip_ansi(text: &str) -> String {
    let mut output = String::new();
    let mut chars = text.chars().peekable();

    while let Some(c) = chars.next() {
        if c == '\x1b' && chars.peek() == Some(&'[') {
            chars.next();

            for c in chars.by_ref() {
                if c.is_ascii_alphabetic() {
                    break;
                }
            }
        } else {
            output.push(c);
        }
    }

    output
}

pub fn js(code: &str) -> String {
    format!("node -e '{}'", code)
}
