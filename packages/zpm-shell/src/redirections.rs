use std::fs::OpenOptions;
use std::path::Path;
use std::thread::JoinHandle;

use crate::ast::RedirectType;
use crate::error::ShellError;
use crate::interpreter::Stdio;
use crate::io::{self, Handle, is_closed_pipe_error};
use crate::stringify::format_number;
use crate::utils::{fs_error_message, js_number, resolve_path};

/// A redirection, once its target has been interpolated.
#[derive(Debug, Clone)]
pub(crate) struct Redirection {
    pub kind: RedirectType,
    pub fd: Option<u32>,
    pub target: String,
}

pub(crate) type Helper = JoinHandle<Result<(), ShellError>>;

enum Input {
    Handle(Handle),
    Text(String),
}

#[derive(Clone, Copy)]
enum OutputStream {
    Stdout,
    Stderr,
}

/// The streams a command must use once its redirections are applied. All
/// the files are opened while planning, so that commands that only validate
/// their redirections (`FOO=bar > file`) report the same errors.
#[derive(Default)]
pub(crate) struct RedirectionPlan {
    inputs: Vec<Input>,
    stdout: Option<Vec<Handle>>,
    stderr: Option<Vec<Handle>>,
}

fn bad_file_descriptor(target: &str) -> ShellError {
    ShellError::recoverable(format!("Bad file descriptor: \"{}\"", format_number(js_number(target))))
}

fn unsupported_file_descriptor(fd: u32) -> ShellError {
    ShellError::fatal(format!("Unsupported file descriptor: \"{}\"", fd))
}

fn check_input_fd(fd: Option<u32>) -> Result<(), ShellError> {
    match fd {
        None | Some(0) => Ok(()),
        Some(fd) => Err(unsupported_file_descriptor(fd)),
    }
}

fn output_stream(fd: Option<u32>) -> Result<OutputStream, ShellError> {
    match fd {
        None | Some(1) => Ok(OutputStream::Stdout),
        Some(2) => Ok(OutputStream::Stderr),
        Some(fd) => Err(unsupported_file_descriptor(fd)),
    }
}

fn is_dev_null(target: &str, resolved: &Path) -> bool {
    target == "/dev/null" || resolved == Path::new("/dev/null")
}

fn open_input(target: &str, cwd: &Path) -> Result<Handle, ShellError> {
    let path
        = resolve_path(cwd, target);

    if is_dev_null(target, &path) {
        return Ok(Handle::Null);
    }

    std::fs::File::open(&path)
        .map(Handle::from_file)
        .map_err(|error| ShellError::fatal(fs_error_message(&error, "open", &path)))
}

fn open_output(target: &str, cwd: &Path, append: bool) -> Result<Handle, ShellError> {
    let path
        = resolve_path(cwd, target);

    if is_dev_null(target, &path) {
        return Ok(Handle::Null);
    }

    let mut options
        = OpenOptions::new();

    options.create(true);

    if append {
        options.append(true);
    } else {
        options.write(true).truncate(true);
    }

    options.open(&path)
        .map(Handle::from_file)
        .map_err(|error| ShellError::fatal(fs_error_message(&error, "open", &path)))
}

impl RedirectionPlan {
    pub fn new(redirections: &[Redirection], stdio: &Stdio, cwd: &Path) -> Result<Self, ShellError> {
        let mut plan
            = RedirectionPlan::default();

        // Redirections are applied in order: `>&2` and `2>&1` refer to where
        // the stream goes at this point, so `cmd > file 2>&1` sends both
        // streams to the file. Multiple outputs for the same stream are all
        // written to, and multiple inputs are read one after the other.
        for redirection in redirections {
            let target
                = redirection.target.as_str();

            match redirection.kind {
                RedirectType::Input => {
                    check_input_fd(redirection.fd)?;
                    plan.inputs.push(Input::Handle(open_input(target, cwd)?));
                },

                RedirectType::HereString => {
                    check_input_fd(redirection.fd)?;
                    plan.inputs.push(Input::Text(format!("{}\n", target)));
                },

                RedirectType::InputFd => {
                    check_input_fd(redirection.fd)?;

                    if js_number(target) != 0.0 {
                        return Err(bad_file_descriptor(target));
                    }

                    plan.inputs.push(Input::Handle(stdio.stdin.clone()));
                },

                RedirectType::Output | RedirectType::Append => {
                    let stream
                        = output_stream(redirection.fd)?;

                    let handle
                        = open_output(target, cwd, redirection.kind == RedirectType::Append)?;

                    plan.push_output(stream, handle);
                },

                RedirectType::OutputFd => {
                    let stream
                        = output_stream(redirection.fd)?;

                    let source = match js_number(target) {
                        1.0 => OutputStream::Stdout,
                        2.0 => OutputStream::Stderr,
                        _ => return Err(bad_file_descriptor(target)),
                    };

                    for handle in plan.current_outputs(source, stdio) {
                        plan.push_output(stream, handle);
                    }
                },
            }
        }

        Ok(plan)
    }

    pub fn has_inputs(&self) -> bool {
        !self.inputs.is_empty()
    }

    fn outputs_mut(&mut self, stream: OutputStream) -> &mut Option<Vec<Handle>> {
        match stream {
            OutputStream::Stdout => &mut self.stdout,
            OutputStream::Stderr => &mut self.stderr,
        }
    }

    fn current_outputs(&self, stream: OutputStream, stdio: &Stdio) -> Vec<Handle> {
        let (outputs, default) = match stream {
            OutputStream::Stdout => (&self.stdout, &stdio.stdout),
            OutputStream::Stderr => (&self.stderr, &stdio.stderr),
        };

        outputs.clone()
            .unwrap_or_else(|| vec![default.clone()])
    }

    fn push_output(&mut self, stream: OutputStream, handle: Handle) {
        let outputs
            = self.outputs_mut(stream).get_or_insert_with(Vec::new);

        if !outputs.iter().any(|output| output.is_same(&handle)) {
            outputs.push(handle);
        }
    }

    /// Creates the streams the command will use, along with the threads
    /// feeding them; they must be joined once the command is done and the
    /// streams are closed.
    pub fn into_stdio(self, stdio: Stdio) -> Result<(Stdio, Vec<Helper>), ShellError> {
        let mut helpers
            = Vec::new();

        let mut inputs
            = self.inputs;

        let stdin = match inputs.len() {
            0 => stdio.stdin,
            1 if matches!(inputs[0], Input::Handle(_)) => match inputs.pop() {
                Some(Input::Handle(handle)) => handle,
                _ => unreachable!(),
            },
            _ => {
                let (reader, writer)
                    = io::pipe().map_err(ShellError::from_io)?;

                helpers.push(spawn_helper(move || feed_inputs(inputs, writer))?);
                reader
            },
        };

        let stdout = match self.stdout {
            Some(outputs) => fan_out(outputs, &mut helpers)?,
            None => stdio.stdout,
        };

        let stderr = match self.stderr {
            Some(outputs) => fan_out(outputs, &mut helpers)?,
            None => stdio.stderr,
        };

        Ok((Stdio {stdin, stdout, stderr}, helpers))
    }
}

fn spawn_helper<F: FnOnce() -> Result<(), ShellError> + Send + 'static>(f: F) -> Result<Helper, ShellError> {
    std::thread::Builder::new()
        .name("zpm-shell-redirection".to_string())
        .spawn(f)
        .map_err(ShellError::from_io)
}

fn feed_inputs(inputs: Vec<Input>, writer: Handle) -> Result<(), ShellError> {
    for input in inputs {
        match input {
            Input::Text(text) => match writer.write_str(&text) {
                Ok(()) => {},
                Err(error) if is_closed_pipe_error(&error) => return Ok(()),
                Err(error) => return Err(ShellError::from_io(error)),
            },

            Input::Handle(handle) => {
                if !handle.copy_to(&writer).map_err(ShellError::from_io)? {
                    return Ok(());
                }
            },
        }
    }

    Ok(())
}

fn fan_out(mut outputs: Vec<Handle>, helpers: &mut Vec<Helper>) -> Result<Handle, ShellError> {
    if outputs.len() == 1 {
        return Ok(outputs.pop().unwrap());
    }

    let (reader, writer)
        = io::pipe().map_err(ShellError::from_io)?;

    helpers.push(spawn_helper(move || tee(reader, outputs))?);
    Ok(writer)
}

fn tee(reader: Handle, mut outputs: Vec<Handle>) -> Result<(), ShellError> {
    let mut buffer
        = vec![0u8; 64 * 1024];

    loop {
        let size = match reader.read(&mut buffer) {
            Ok(0) => return Ok(()),
            Ok(size) => size,
            Err(error) if error.kind() == std::io::ErrorKind::Interrupted => continue,
            Err(error) => return Err(ShellError::from_io(error)),
        };

        let mut error = None;

        outputs.retain(|output| match output.write_all(&buffer[..size]) {
            Ok(()) => true,
            Err(write_error) if is_closed_pipe_error(&write_error) => false,
            Err(write_error) => {
                error.get_or_insert(write_error);
                true
            },
        });

        if let Some(error) = error {
            return Err(ShellError::from_io(error));
        }

        // Nobody reads anymore; closing our end tells the writer
        if outputs.is_empty() {
            return Ok(());
        }
    }
}
