//! What the terminal interfaces built with cursive (`yarn tasks ui`, `yarn
//! upgrade-interactive`) share: their colors, and the helpers their views
//! draw with.

pub mod theme;

use std::sync::{Mutex, MutexGuard};
use std::time::{SystemTime, UNIX_EPOCH};

use cursive::style::Style;
use cursive::utils::markup::StyledString;
use cursive::Printer;

pub fn now_ms() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|duration| duration.as_millis() as u64)
        .unwrap_or_default()
}

/// Locks a model shared by the views and the callbacks of an interface; one
/// of them panicking mustn't take the others down.
pub fn lock<T>(model: &Mutex<T>) -> MutexGuard<'_, T> {
    model.lock().unwrap_or_else(|poisoned| poisoned.into_inner())
}

/// Prints `text` truncated to `width` columns, and returns how many columns
/// it took.
pub fn print_clipped(printer: &Printer, x: usize, y: usize, text: &StyledString, width: usize) -> usize {
    if width == 0 {
        return 0;
    }

    let printer
        = printer.offset((x, y)).cropped((width, 1));

    printer.print_styled((0, 0), text);
    text.width().min(width)
}

/// Paints a whole row with the given style (the background of a selection,
/// of a status bar, ...).
pub fn fill_row(printer: &Printer, y: usize, style: Style) {
    printer.with_style(style, |printer| {
        printer.print_hline((0, y), printer.size.x, " ");
    });
}
