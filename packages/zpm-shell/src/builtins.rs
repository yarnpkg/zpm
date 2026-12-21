use std::collections::BTreeMap;
use std::path::PathBuf;
use std::sync::Arc;
use std::time::Duration;

use crate::error::ShellError;
use crate::interpreter::{Builtin, BuiltinContext};
use crate::utils::{fs_error_message, js_number, js_parse_int, resolve_path};

pub(crate) fn default_builtins() -> BTreeMap<String, Builtin> {
    let mut builtins: BTreeMap<String, Builtin>
        = BTreeMap::new();

    builtins.insert("cd".to_string(), Arc::new(cd));
    builtins.insert("pwd".to_string(), Arc::new(pwd));
    builtins.insert(":".to_string(), Arc::new(|_: &[String], _: &mut BuiltinContext| Ok(0)));
    builtins.insert("true".to_string(), Arc::new(|_: &[String], _: &mut BuiltinContext| Ok(0)));
    builtins.insert("false".to_string(), Arc::new(|_: &[String], _: &mut BuiltinContext| Ok(1)));
    builtins.insert("exit".to_string(), Arc::new(exit));
    builtins.insert("echo".to_string(), Arc::new(echo));
    builtins.insert("sleep".to_string(), Arc::new(sleep));
    builtins.insert("unset".to_string(), Arc::new(unset));
    builtins.insert("wait".to_string(), Arc::new(wait));

    builtins
}

fn home_dir(context: &BuiltinContext) -> PathBuf {
    let variable
        = if cfg!(windows) {"USERPROFILE"} else {"HOME"};

    if let Some(home) = context.state.environment.get(variable).filter(|home| !home.is_empty()) {
        return PathBuf::from(home);
    }

    #[allow(deprecated)]
    std::env::home_dir()
        .unwrap_or_else(|| context.state.cwd.clone())
}

fn cd(args: &[String], context: &mut BuiltinContext) -> Result<i32, ShellError> {
    let target = match args.first() {
        Some(target) => target.clone(),
        None => home_dir(context).to_string_lossy().into_owned(),
    };

    let resolved_target
        = resolve_path(&context.state.cwd, &target);

    match std::fs::metadata(&resolved_target) {
        Ok(metadata) if metadata.is_dir() => {
        },

        Ok(_) => {
            return Err(ShellError::recoverable(format!("cd: not a directory: {}", target)));
        },

        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
            return Err(ShellError::recoverable(format!("cd: no such file or directory: {}", target)));
        },

        Err(error) if error.kind() == std::io::ErrorKind::NotADirectory => {
            return Err(ShellError::recoverable(format!("cd: not a directory: {}", target)));
        },

        Err(error) => {
            return Err(ShellError::fatal(fs_error_message(&error, "stat", &resolved_target)));
        },
    }

    let previous_cwd
        = std::mem::replace(&mut context.state.cwd, resolved_target);

    context.state.environment.set("PWD", context.state.cwd.to_string_lossy());
    context.state.environment.set("OLDPWD", previous_cwd.to_string_lossy());

    Ok(0)
}

fn pwd(_args: &[String], context: &mut BuiltinContext) -> Result<i32, ShellError> {
    let _ = context.stdout.write_str(&format!("{}\n", context.state.cwd.display()));
    Ok(0)
}

fn exit(args: &[String], context: &mut BuiltinContext) -> Result<i32, ShellError> {
    let raw = match args.first() {
        Some(code) => code.clone(),
        None => context.state.variables.get("?").cloned().unwrap_or_else(|| "0".to_string()),
    };

    let exit_code = match js_parse_int(&raw) {
        Some(code) if code.is_finite() => code as i64 as i32,
        _ => {
            let _ = context.stderr.write_str(&format!("exit: {}: numeric argument required\n", raw));
            2
        },
    };

    context.state.exit_code = Some(exit_code);
    Ok(exit_code)
}

fn echo(args: &[String], context: &mut BuiltinContext) -> Result<i32, ShellError> {
    let _ = context.stdout.write_str(&format!("{}\n", args.join(" ")));
    Ok(0)
}

fn sleep(args: &[String], context: &mut BuiltinContext) -> Result<i32, ShellError> {
    let Some(time) = args.first() else {
        return Err(ShellError::recoverable("sleep: missing operand"));
    };

    // TODO: support unit suffixes
    let seconds
        = js_number(time);

    if seconds.is_nan() {
        return Err(ShellError::recoverable(format!("sleep: invalid time interval '{}'", time)));
    }

    let duration = match seconds > 0.0 {
        true => Duration::try_from_secs_f64(seconds).ok(),
        false => Some(Duration::ZERO),
    };

    context.sleep(duration)?;
    Ok(0)
}

fn unset(args: &[String], context: &mut BuiltinContext) -> Result<i32, ShellError> {
    for name in args {
        context.state.environment.remove(name);
        context.state.variables.remove(name);
    }

    Ok(0)
}

/// Waits for the background jobs started by the shell. They end with the
/// command line that started them anyway; this lets scripts written for other
/// shells (`a & b & wait`) run as well.
fn wait(args: &[String], context: &mut BuiltinContext) -> Result<i32, ShellError> {
    if !args.is_empty() {
        return Err(ShellError::recoverable("wait: waiting for specific jobs isn't supported"));
    }

    for job in std::mem::take(&mut context.state.background_jobs) {
        if let Err(payload) = job.join() {
            std::panic::resume_unwind(payload);
        }
    }

    Ok(0)
}
