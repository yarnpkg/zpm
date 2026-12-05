//! The colors and glyphs of the states of the tasks, on top of the colors
//! the terminal interfaces share.

use cursive::style::Color;

pub use crate::tui::theme::Colors;

use super::model::RunStatus;

impl Colors {
    pub fn status(&self, status: Option<RunStatus>) -> Color {
        match status {
            None => self.mute,
            Some(RunStatus::Queued) => self.dim,
            Some(RunStatus::Running) => self.accent,
            Some(RunStatus::WarmingUp) => self.warning,
            Some(RunStatus::Live) | Some(RunStatus::Succeeded) => self.success,
            Some(RunStatus::Failed) => self.danger,
            Some(RunStatus::Cancelled) => self.mute,
        }
    }
}

/// The dot shown next to a task: filled while something happens or once it
/// happened, hollow for the tasks that didn't run.
pub fn status_glyph(status: Option<RunStatus>, tick: u64) -> &'static str {
    match status {
        None => "○",
        Some(RunStatus::Queued) => "◌",
        Some(status) if status.is_active() => ["●", "◉"][(tick % 2) as usize],
        Some(RunStatus::Failed) => "✕",
        Some(RunStatus::Cancelled) => "⊘",
        Some(_) => "●",
    }
}
