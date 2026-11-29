use std::ops::ControlFlow;

use tokio::process::{ChildStderr, ChildStdout};

use crate::script::read_output_lines;

use super::super::{
    coordinator_commands::{CommandSender, CoordinatorCommand},
    coordinator_state::ContextualTaskId,
};

pub async fn stream_output(
    stdout: ChildStdout,
    stderr: ChildStderr,
    task_id: ContextualTaskId,
    command_tx: CommandSender,
) {
    read_output_lines(stdout, stderr, |stream, line| {
        match line {
            Ok(line) => {
                let command = CoordinatorCommand::TaskOutput {
                    task_id: task_id.clone(),
                    line,
                    stream,
                };

                if command_tx.send(command).is_err() {
                    return ControlFlow::Break(());
                }
            }

            Err(e) => {
                eprintln!("{} read error for task {:?}: {}", stream.as_str(), task_id, e);
            }
        }

        ControlFlow::Continue(())
    }).await;
}
