//! The views of the upgrade interface. They draw from the shared model, so
//! that what they show is always the latest state.

use std::sync::{Arc, Mutex};

use cursive::direction::Direction;
use cursive::event::{Event, EventResult, Key, MouseEvent};
use cursive::style::{Effect, Style};
use cursive::utils::markup::StyledString;
use cursive::view::CannotFocus;
use cursive::{Printer, Vec2, View};
use zpm_utils::ToFileString;

use crate::tui::theme::Colors;
use crate::tui::{fill_row, lock, now_ms, print_clipped};

use super::diff::{diff_ranges, Tone};
use super::model::{display_range, Cell, Column, Model, Row};

pub type SharedModel = Arc<Mutex<Model>>;

const SPINNER: [&str; 10] = ["⠋", "⠙", "⠹", "⠸", "⠼", "⠴", "⠦", "⠧", "⠇", "⠏"];

fn spinner() -> &'static str {
    SPINNER[(now_ms() / 80 % SPINNER.len() as u64) as usize]
}

/// The radio button in front of each version.
fn gem(selected: bool) -> &'static str {
    if selected {"◉"} else {"◯"}
}

fn tone_style(colors: &Colors, tone: Tone) -> Style {
    let color = match tone {
        Tone::Unchanged => colors.fg,
        Tone::Modifier => colors.mute,
        Tone::Major => colors.danger,
        Tone::Minor => colors.warning,
        Tone::Patch | Tone::Added => colors.success,
        Tone::Prerelease => colors.accent,
    };

    // Without colors, what changed still stands out
    if !colors.enabled && tone != Tone::Unchanged {
        return colors.bold(color);
    }

    colors.text(color)
}

/// The bar at the top: the project, and how far the resolution went.
pub struct HeaderView {
    model: SharedModel,
    colors: Colors,
}

impl HeaderView {
    pub fn new(model: SharedModel, colors: Colors) -> Self {
        Self {model, colors}
    }
}

impl View for HeaderView {
    fn draw(&self, printer: &Printer) {
        let model
            = lock(&self.model);

        let c
            = &self.colors;

        let mut left
            = StyledString::new();

        left.append_styled(" ❋ yarn", c.bold(c.accent));
        left.append_styled("  upgrade-interactive", c.text(c.dim));
        left.append_styled("  ·  ", c.text(c.mute));
        left.append_styled(model.project_name.clone(), c.bold(c.fg));

        let mut right
            = StyledString::new();

        let loading
            = model.loading_count();

        if loading > 0 {
            let total
                = model.rows.len();

            right.append_styled(format!("{} fetching the versions {}/{} ", spinner(), total - loading, total), c.text(c.accent));
        } else {
            match model.upgradable_count() {
                0 => right.append_styled("● up to date ", c.text(c.success)),
                1 => right.append_styled("● 1 dependency to upgrade ", c.text(c.success)),
                count => right.append_styled(format!("● {} dependencies to upgrade ", count), c.text(c.success)),
            }
        }

        let width
            = printer.size.x;

        let right_width
            = right.width().min(width);

        print_clipped(printer, 0, 0, &left, width.saturating_sub(right_width + 1));
        print_clipped(printer, width - right_width, 0, &right, right_width);
    }

    fn required_size(&mut self, constraint: Vec2) -> Vec2 {
        Vec2::new(constraint.x, 1)
    }
}

/// The keys, like Yarn 4 lists them.
pub struct PromptView {
    colors: Colors,
    width: usize,
}

impl PromptView {
    pub fn new(colors: Colors) -> Self {
        Self {colors, width: 0}
    }

    /// The width of the first column of keys.
    const COLUMN_WIDTH: usize = 50;

    fn lines(&self) -> Vec<StyledString> {
        let c
            = &self.colors;

        let line = |parts: &[&str]| {
            let mut line
                = StyledString::new();

            line.append_styled(" Press ", c.text(c.dim));

            // Keys and words alternate
            for (index, part) in parts.iter().enumerate() {
                if index % 2 == 0 {
                    line.append_styled(*part, c.bold(c.accent));
                } else {
                    line.append_styled(*part, c.text(c.dim));
                }
            }

            line
        };

        let left = [
            line(&["<up>", "/", "<down>", " to select packages."]),
            line(&["<left>", "/", "<right>", " to select versions."]),
            line(&["c", "/", "r", "/", "l", " to select all ", "current", "/", "range", "/", "latest", "."]),
        ];

        let right = [
            line(&["<enter>", " to install."]),
            line(&["<ctrl+c>", " to abort."]),
        ];

        if self.width < Self::COLUMN_WIDTH + right.iter().map(StyledString::width).max().unwrap_or(0) {
            return left.into_iter().chain(right).collect();
        }

        let mut lines
            = left.to_vec();

        for (line, right) in lines.iter_mut().zip(right) {
            line.append_plain(" ".repeat(Self::COLUMN_WIDTH.saturating_sub(line.width())));
            line.append(right);
        }

        lines
    }
}

impl View for PromptView {
    fn draw(&self, printer: &Printer) {
        // The first row is left blank
        for (y, line) in self.lines().iter().enumerate() {
            print_clipped(printer, 0, y + 1, line, printer.size.x);
        }
    }

    fn layout(&mut self, size: Vec2) {
        self.width = size.x;
    }

    fn required_size(&mut self, constraint: Vec2) -> Vec2 {
        self.width = constraint.x;

        // A blank row above and below the keys
        Vec2::new(constraint.x, self.lines().len() + 2)
    }
}

/// The dependencies, one row each, with the versions to pick from.
pub struct ListView {
    model: SharedModel,
    colors: Colors,
    offset: usize,
    height: usize,
}

/// Rows taken by the titles of the columns and the line below them.
const LIST_HEADER_HEIGHT: usize = 2;

/// The narrowest a column of versions gets.
const MIN_COLUMN_WIDTH: usize = 17;

struct Layout {
    name_width: usize,
    column_width: usize,
}

impl ListView {
    pub fn new(model: SharedModel, colors: Colors) -> Self {
        Self {model, colors, offset: 0, height: 0}
    }

    fn visible_rows(&self) -> usize {
        self.height.saturating_sub(LIST_HEADER_HEIGHT).max(1)
    }

    fn scroll_to_cursor(&mut self) {
        let model
            = lock(&self.model);

        let listed
            = model.listed_rows();

        let visible
            = self.visible_rows();

        if let Some(position) = model.cursor_position(&listed) {
            if position < self.offset {
                self.offset = position;
            } else if position >= self.offset + visible {
                self.offset = position + 1 - visible;
            }
        }

        self.offset = self.offset.min(listed.len().saturating_sub(visible));
    }

    fn label(row: &Row) -> (String, String) {
        let tags
            = row.tags();

        let tags = match tags.is_empty() {
            true => String::new(),
            false => format!(" {}", tags.join(" ")),
        };

        (row.ident.to_file_string(), tags)
    }

    fn columns(model: &Model, width: usize) -> Layout {
        let label_width = model.rows.iter()
            .map(|row| {
                let (name, tags) = Self::label(row);
                name.chars().count() + tags.chars().count()
            })
            .max()
            .unwrap_or(0);

        let range_width = model.rows.iter()
            .flat_map(|row| {
                let current
                    = display_range(&row.ident, &row.range);

                let suggestions = [&row.range_cell, &row.latest_cell].into_iter()
                    .filter_map(Cell::suggestion)
                    .map(|suggestion| display_range(&row.ident, &suggestion.range));

                std::iter::once(current).chain(suggestions)
            })
            .map(|range| range.chars().count())
            .max()
            .unwrap_or(0);

        // The radio button, a space, the range, and some room before the
        // next column
        let column_width
            = (range_width + 4).max(MIN_COLUMN_WIDTH);

        // Enough room for the question, unless the columns need it
        let available
            = width.saturating_sub(2 + 3 * column_width);

        let name_width
            = (label_width + 4).max(QUESTION.chars().count() + 2).min(available).max(12);

        Layout {name_width, column_width}
    }

    fn draw_header(&self, printer: &Printer, layout: &Layout) {
        let c
            = &self.colors;

        let mut question
            = StyledString::new();

        question.append_styled("? ", c.bold(c.success));
        question.append_styled(&QUESTION[2..], c.bold(c.fg));

        print_clipped(printer, 2, 0, &question, layout.name_width.saturating_sub(1));

        for (index, column) in Column::ALL.iter().enumerate() {
            let title
                = StyledString::styled(column.title(), c.bold(c.mute).combine(Effect::Underline));

            print_clipped(printer, 2 + layout.name_width + index * layout.column_width, 0, &title, layout.column_width);
        }

        printer.with_style(c.text(c.line), |printer| {
            printer.print_hline((0, 1), printer.size.x, "─");
        });
    }

    fn draw_row(&self, printer: &Printer, y: usize, layout: &Layout, row: &Row, active: bool) {
        let c
            = &self.colors;

        let width
            = printer.size.x;

        let selection
            = c.selection(printer.focused);

        if active {
            fill_row(printer, y, selection);
        }

        let style_on = |style: Style| {
            if active {
                style.combine(selection)
            } else {
                style
            }
        };

        let pad_style
            = style_on(c.text(if active {c.dim} else {c.line}));

        // Dashes from the end of a label to the given column, which tie the
        // name of the dependency to its versions
        let pad = |text: &mut StyledString, until: usize| {
            let length
                = until.saturating_sub(text.width() + 1);

            if length > 1 {
                text.append_styled(format!(" {}", "-".repeat(length - 1)), pad_style);
            } else if length == 1 {
                text.append_styled(" ", pad_style);
            }
        };

        let mut text
            = StyledString::new();

        text.append_styled(if active {"▌ "} else {"  "}, style_on(c.text(c.accent)));

        let (name, tags)
            = Self::label(row);

        text.append_styled(name, style_on(c.bold(c.fg)));
        text.append_styled(tags, style_on(c.text(c.mute)));

        pad(&mut text, 2 + layout.name_width);
        text.append_styled(" ", style_on(c.text(c.fg)));

        for (index, column) in Column::ALL.into_iter().enumerate() {
            let start
                = 2 + layout.name_width + index * layout.column_width;

            if text.width() < start {
                text.append_styled(" ".repeat(start - text.width()), style_on(c.text(c.fg)));
            }

            let is_last
                = index + 1 == Column::ALL.len();

            let selected
                = row.selection == column;

            let gem_style
                = style_on(c.text(if selected {c.success} else {c.mute}));

            let segments = match (column, row.cell(column)) {
                (Column::Current, _) => {
                    Some(vec![(display_range(&row.ident, &row.range), Tone::Unchanged)])
                },

                (_, Some(Cell::Suggestion(suggestion))) => {
                    Some(diff_ranges(&display_range(&row.ident, &row.range), &display_range(&row.ident, &suggestion.range)))
                },

                (_, Some(Cell::Loading)) => {
                    text.append_styled(spinner(), style_on(c.text(c.mute)));
                    None
                },

                (_, Some(Cell::Failed(_))) => {
                    text.append_styled("✕ failed", style_on(c.text(c.danger)));
                    None
                },

                (_, Some(Cell::Empty) | None) => {
                    None
                },
            };

            let Some(segments) = segments else {
                continue;
            };

            text.append_styled(gem(selected), gem_style);
            text.append_styled(" ", style_on(c.text(c.fg)));

            for (segment, tone) in segments {
                let style = if selected {
                    tone_style(c, tone).combine(Effect::Bold)
                } else {
                    tone_style(c, tone)
                };

                text.append_styled(segment, style_on(style));
            }

            if !is_last {
                pad(&mut text, start + layout.column_width);
            }
        }

        print_clipped(printer, 0, y, &text, width);
    }
}

const QUESTION: &str = "? Pick the packages you want to upgrade.";

impl View for ListView {
    fn draw(&self, printer: &Printer) {
        let model
            = lock(&self.model);

        let c
            = &self.colors;

        let layout
            = Self::columns(&model, printer.size.x);

        self.draw_header(printer, &layout);

        let body
            = printer.offset((0, LIST_HEADER_HEIGHT));

        let listed
            = model.listed_rows();

        if listed.is_empty() {
            let message = match model.rows.is_empty() {
                true => " No dependency to upgrade: the project doesn't declare any package from a registry.",
                false => " No upgrades found.",
            };

            print_clipped(&body, 0, 0, &StyledString::styled(message, c.text(c.mute)), body.size.x);
            return;
        }

        for (y, index) in listed.iter().skip(self.offset).take(self.visible_rows()).enumerate() {
            self.draw_row(&body, y, &layout, &model.rows[*index], model.cursor == Some(*index));
        }
    }

    fn layout(&mut self, size: Vec2) {
        self.height = size.y;
        self.scroll_to_cursor();
    }

    fn required_size(&mut self, constraint: Vec2) -> Vec2 {
        constraint
    }

    fn take_focus(&mut self, _source: Direction) -> Result<EventResult, CannotFocus> {
        Ok(EventResult::Consumed(None))
    }

    fn on_event(&mut self, event: Event) -> EventResult {
        let page
            = self.visible_rows().saturating_sub(1).max(1) as isize;

        {
            let mut model
                = lock(&self.model);

            match event {
                Event::Key(Key::Up) | Event::Char('k') => model.move_cursor(-1, true),
                Event::Key(Key::Down) | Event::Char('j') => model.move_cursor(1, true),
                Event::Key(Key::PageUp) => model.move_cursor(-page, false),
                Event::Key(Key::PageDown) => model.move_cursor(page, false),
                Event::Key(Key::Home) => model.move_cursor(isize::MIN / 2, false),
                Event::Key(Key::End) => model.move_cursor(isize::MAX / 2, false),
                Event::Key(Key::Left) => model.cycle_selection(-1),
                Event::Key(Key::Right) => model.cycle_selection(1),

                Event::Mouse { event: MouseEvent::WheelUp, .. } => model.move_cursor(-1, false),
                Event::Mouse { event: MouseEvent::WheelDown, .. } => model.move_cursor(1, false),

                _ => return EventResult::Ignored,
            }
        }

        self.scroll_to_cursor();
        EventResult::Consumed(None)
    }
}

/// The bar at the bottom: where the dependency under the cursor is declared,
/// or why it couldn't be resolved.
pub struct FooterView {
    model: SharedModel,
    colors: Colors,
}

impl FooterView {
    pub fn new(model: SharedModel, colors: Colors) -> Self {
        Self {model, colors}
    }
}

impl View for FooterView {
    fn draw(&self, printer: &Printer) {
        let model
            = lock(&self.model);

        let c
            = &self.colors;

        let bar
            = c.status_bar();

        fill_row(printer, 0, bar);

        let mut left
            = StyledString::new();

        if let Some(row) = model.cursor_row() {
            let error = [&row.range_cell, &row.latest_cell].into_iter()
                .find_map(|cell| match cell {
                    Cell::Failed(message) => Some(message),
                    _ => None,
                });

            match error {
                Some(message) => {
                    left.append_styled(format!(" ✕ {}", message.lines().next().unwrap_or_default()), bar.combine(Effect::Bold));
                },

                None => {
                    left.append_styled(format!(" {}", row.ident.to_file_string()), bar.combine(Effect::Bold));
                    left.append_styled(format!("  {}", model.describe_declarations(row).join(", ")), bar);
                },
            }
        }

        let mut right
            = StyledString::new();

        match model.selected_suggestions().len() {
            0 => {},
            1 => right.append_styled(" 1 upgrade selected ", bar.combine(Effect::Bold)),
            count => right.append_styled(format!(" {} upgrades selected ", count), bar.combine(Effect::Bold)),
        }

        let width
            = printer.size.x;

        let right_width
            = right.width().min(width / 2);

        print_clipped(printer, 0, 0, &left, width.saturating_sub(right_width + 1));
        print_clipped(printer, width - right_width, 0, &right, right_width);
    }

    fn required_size(&mut self, constraint: Vec2) -> Vec2 {
        Vec2::new(constraint.x, 1)
    }
}
