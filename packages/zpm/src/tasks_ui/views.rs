//! The views of the terminal UI. They draw from the shared model, so that
//! what they show is always the latest state, and turn the keys they handle
//! into calls to the controller.

use std::sync::{Arc, Mutex, MutexGuard};

use cursive::event::{Event, EventResult, Key, MouseButton, MouseEvent};
use cursive::style::{Color, ColorStyle, Style};
use cursive::utils::markup::StyledString;
use cursive::view::{CannotFocus, ViewWrapper};
use cursive::views::PaddedView;
use cursive::direction::Direction;
use cursive::{Printer, Vec2, View};

use super::controller;
use super::model::{
    format_clock,
    format_duration,
    format_relative,
    format_version,
    short_context_id,
    Connection,
    Model,
    Row,
    Selection,
    Tone,
};
use super::theme::{status_glyph, Colors};
use super::now_ms;

pub type SharedModel = Arc<Mutex<Model>>;

fn lock(model: &SharedModel) -> MutexGuard<'_, Model> {
    model.lock().unwrap_or_else(|poisoned| poisoned.into_inner())
}

/// Blinking dots tick twice per second.
fn tick() -> u64 {
    now_ms() / 500
}

/// Prints `text` truncated to `width` columns, and returns how many columns
/// it took.
fn print_clipped(printer: &Printer, x: usize, y: usize, text: &StyledString, width: usize) -> usize {
    if width == 0 {
        return 0;
    }

    let printer
        = printer.offset((x, y)).cropped((width, 1));

    printer.print_styled((0, 0), text);
    text.width().min(width)
}

fn fill_row(printer: &Printer, y: usize, style: Style) {
    printer.with_style(style, |printer| {
        printer.print_hline((0, y), printer.size.x, " ");
    });
}

fn fill(printer: &Printer) {
    for y in 0..printer.size.y {
        printer.print_hline((0, y), printer.size.x, " ");
    }
}

/// Paints the whole screen in the color behind the cards, which is also the
/// one the views drawn directly on it (the header) get as their background.
pub struct Backdrop<V> {
    view: V,
    back: Color,
}

impl<V> Backdrop<V> {
    pub fn new(view: V, back: Color) -> Self {
        Self {view, back}
    }
}

impl<V: View> ViewWrapper for Backdrop<V> {
    cursive::wrap_impl!(self.view: V);

    fn wrap_draw(&self, printer: &Printer) {
        printer.with_style(ColorStyle::back(self.back), |printer| {
            fill(printer);
            self.view.draw(printer);
        });
    }
}

/// A surface of the interface, like the cards of the web panel: a block of
/// color rather than borders. Borders are made of box characters, whose
/// vertical lines don't join in terminals that space their lines out (the
/// one of the playground of the website, for instance).
pub struct Card<V> {
    view: PaddedView<V>,
    back: Color,
}

impl<V> Card<V> {
    pub fn new(view: V, back: Color) -> Self {
        Self {view: PaddedView::lrtb(1, 1, 0, 0, view), back}
    }
}

impl<V: View> ViewWrapper for Card<V> {
    cursive::wrap_impl!(self.view: PaddedView<V>);

    fn wrap_draw(&self, printer: &Printer) {
        printer.with_style(ColorStyle::back(self.back), |printer| {
            fill(printer);
            self.view.draw(printer);
        });
    }
}

/// Draws a view in the color of its background, which makes invisible what
/// it draws without a style of its own: the track of the scrollbar of a
/// scroll view, which cursive draws with `|`.
pub struct Quiet<V> {
    view: V,
    back: Color,
}

impl<V> Quiet<V> {
    pub fn new(view: V, back: Color) -> Self {
        Self {view, back}
    }
}

impl<V: View> ViewWrapper for Quiet<V> {
    cursive::wrap_impl!(self.view: V);

    fn wrap_draw(&self, printer: &Printer) {
        printer.with_style(ColorStyle::new(self.back, self.back), |printer| {
            self.view.draw(printer);
        });
    }
}

/// The bar at the top: the project, and the state of the daemon.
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
        left.append_styled("  tasks", c.text(c.dim));
        left.append_styled("  ·  ", c.text(c.mute));
        left.append_styled(model.project_name.clone(), c.bold(c.fg));

        let active
            = model.active_run_count();

        // From the most detailed to the shortest: the first one that leaves
        // room for the name of the project is shown.
        let variants: Vec<StyledString> = (0..3).map(|level| {
            let mut right
                = StyledString::new();

            if active > 0 && level < 2 {
                right.append_styled(format!("◉ {} running", active), c.text(c.accent));
                right.append_styled("   ", c.text(c.mute));
            }

            match &model.connection {
                Connection::Connected => {
                    right.append_styled("● ", c.text(c.success));

                    if level == 0 {
                        right.append_styled(format!("daemon v{} ", format_version(&model.version)), c.text(c.dim));
                    }
                },

                Connection::Disconnected(reason) => {
                    right.append_styled("● ", c.text(c.danger));

                    match level {
                        0 => right.append_styled(format!("disconnected: {} ", reason), c.text(c.danger)),
                        1 => right.append_styled("disconnected ", c.text(c.danger)),
                        _ => {},
                    }
                },
            }

            right
        }).collect();

        let width
            = printer.size.x;

        let right = variants.iter()
            .find(|right| left.width() + right.width() < width)
            .unwrap_or_else(|| variants.last().unwrap());

        let right_width
            = right.width().min(width);

        let left_width
            = width.saturating_sub(right_width + 1);

        print_clipped(printer, 0, 0, &left, left_width);
        print_clipped(printer, width - right_width, 0, right, right_width);
    }

    fn required_size(&mut self, constraint: Vec2) -> Vec2 {
        Vec2::new(constraint.x, 1)
    }
}

/// The tasks of the project, grouped by workspace, with the filter on top.
pub struct TaskListView {
    model: SharedModel,
    colors: Colors,
    offset: usize,
    height: usize,
}

/// Rows taken by the filter line and the space below it.
const LIST_HEADER_HEIGHT: usize = 2;

impl TaskListView {
    pub fn new(model: SharedModel, colors: Colors) -> Self {
        Self {model, colors, offset: 0, height: 0}
    }

    fn visible_rows(&self) -> usize {
        self.height.saturating_sub(LIST_HEADER_HEIGHT).max(1)
    }

    fn scroll_to_selection(&mut self) {
        let model
            = lock(&self.model);

        let rows
            = model.rows();

        let visible
            = self.visible_rows();

        if let Some(index) = model.selected_row_index(&rows) {
            if index < self.offset {
                self.offset = index;
            } else if index >= self.offset + visible {
                self.offset = index + 1 - visible;
            }
        }

        self.offset = self.offset.min(rows.len().saturating_sub(visible));
    }

    fn draw_row(&self, printer: &Printer, y: usize, model: &Model, row: &Row, selected: bool) {
        let c
            = &self.colors;

        let width
            = printer.size.x;

        if selected {
            fill_row(printer, y, c.selection(printer.focused));
        }

        let style_on = |style: Style| {
            if selected {
                style.combine(c.selection(printer.focused))
            } else {
                style
            }
        };

        match row {
            Row::Workspace { name, count, collapsed } => {
                let mut text
                    = StyledString::new();

                text.append_styled(if *collapsed {" ▸ "} else {" ▾ "}, style_on(c.text(c.mute)));
                text.append_styled(name.clone(), style_on(c.bold(c.mute)));

                let count
                    = StyledString::styled(format!("{} ", count), style_on(c.text(c.mute)));

                let count_width
                    = count.width();

                print_clipped(printer, 0, y, &text, width.saturating_sub(count_width + 1));
                print_clipped(printer, width.saturating_sub(count_width), y, &count, count_width);
            },

            Row::Task { index, key, highlights } => {
                let task
                    = &model.tasks[*index];

                let latest
                    = model.latest_run(key);

                let status
                    = latest.map(|run| run.status);

                let mut text
                    = StyledString::new();

                text.append_styled(if selected {"▌  "} else {"   "}, style_on(c.text(c.accent)));
                text.append_styled(status_glyph(status, tick()), style_on(c.text(c.status(status))));
                text.append_styled(" ", style_on(c.text(c.fg)));

                for (position, character) in task.task_name.chars().enumerate() {
                    let style = if highlights.contains(&position) {
                        c.bold(c.accent)
                    } else if selected {
                        c.bold(c.fg)
                    } else {
                        c.text(c.fg)
                    };

                    text.append_styled(character.to_string(), style_on(style));
                }

                if task.is_long_lived {
                    text.append_styled(" ∞", style_on(c.text(c.mute)));
                }

                let now
                    = now_ms();

                let time = match latest {
                    Some(run) if run.status.is_active() => format_duration(run.duration(now)),
                    Some(run) => format_relative(run.ended_at.unwrap_or(run.created_at), now),
                    None => String::new(),
                };

                let time
                    = StyledString::styled(format!("{} ", time), style_on(c.text(c.mute)));

                let time_width
                    = time.width();

                print_clipped(printer, 0, y, &text, width.saturating_sub(time_width + 1));
                print_clipped(printer, width.saturating_sub(time_width), y, &time, time_width);
            },
        }
    }
}

impl View for TaskListView {
    fn draw(&self, printer: &Printer) {
        let model
            = lock(&self.model);

        let c
            = &self.colors;

        // The filter
        let mut filter
            = StyledString::new();

        if model.editing_filter {
            filter.append_styled(" / ", c.bold(c.accent));
            filter.append_styled(model.filter.clone(), c.text(c.fg));
            filter.append_styled("▏", c.text(c.accent));
        } else if !model.filter.is_empty() {
            filter.append_styled(" / ", c.text(c.accent));
            filter.append_styled(model.filter.clone(), c.text(c.dim));
            filter.append_styled("  esc clears", c.text(c.mute));
        } else {
            filter.append_styled(" / ", c.text(c.mute));
            filter.append_styled("filter tasks", c.text(c.mute));
        }

        print_clipped(printer, 0, 0, &filter, printer.size.x);

        printer.with_style(c.text(c.line), |printer| {
            printer.print_hline((0, 1), printer.size.x, "─");
        });

        let rows
            = model.rows();

        let body
            = printer.offset((0, LIST_HEADER_HEIGHT));

        if rows.is_empty() {
            let message = if model.tasks.is_empty() {
                "No task declared in this project."
            } else {
                "No task matches the filter."
            };

            print_clipped(&body, 0, 0, &StyledString::styled(format!(" {}", message), c.text(c.mute)), body.size.x);
        }

        let selected
            = model.selected_row_index(&rows);

        for (y, (index, row)) in rows.iter().enumerate().skip(self.offset).take(self.visible_rows()).enumerate() {
            self.draw_row(&body, y, &model, row, selected == Some(index));
        }

        // Taskfiles that failed to parse, at the bottom
        let errors
            = &model.taskfile_errors;

        for (i, error) in errors.iter().rev().enumerate() {
            let Some(y) = printer.size.y.checked_sub(i + 1) else {
                break;
            };

            let first_line
                = error.message.lines().next().unwrap_or_default();

            let text
                = StyledString::styled(format!(" ⚠ {}: {}", error.workspace, first_line), c.text(c.danger));

            print_clipped(printer, 0, y, &text, printer.size.x);
        }
    }

    fn layout(&mut self, size: Vec2) {
        self.height = size.y;
        self.scroll_to_selection();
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

        let result = {
            let mut model
                = lock(&self.model);

            if model.editing_filter {
                match event {
                    Event::Char(character) => {
                        model.filter.push(character);
                        model.select_first_match();
                        EventResult::Consumed(None)
                    },

                    Event::Key(Key::Backspace) => {
                        model.filter.pop();
                        model.select_first_match();
                        EventResult::Consumed(None)
                    },

                    Event::Key(Key::Esc) => {
                        model.filter.clear();
                        model.editing_filter = false;
                        EventResult::Consumed(None)
                    },

                    Event::Key(Key::Enter) => {
                        model.editing_filter = false;
                        EventResult::Consumed(None)
                    },

                    Event::Key(Key::Up) => {
                        model.move_selection(-1);
                        EventResult::Consumed(None)
                    },

                    Event::Key(Key::Down) => {
                        model.move_selection(1);
                        EventResult::Consumed(None)
                    },

                    _ => EventResult::Ignored,
                }
            } else {
                match event {
                    Event::Char('/') => {
                        model.editing_filter = true;
                        EventResult::Consumed(None)
                    },

                    Event::Key(Key::Esc) if !model.filter.is_empty() => {
                        model.filter.clear();
                        EventResult::Consumed(None)
                    },

                    Event::Key(Key::Up) | Event::Char('k') => {
                        model.move_selection(-1);
                        EventResult::Consumed(None)
                    },

                    Event::Key(Key::Down) | Event::Char('j') => {
                        model.move_selection(1);
                        EventResult::Consumed(None)
                    },

                    Event::Key(Key::PageUp) => {
                        model.move_selection(-page);
                        EventResult::Consumed(None)
                    },

                    Event::Key(Key::PageDown) => {
                        model.move_selection(page);
                        EventResult::Consumed(None)
                    },

                    Event::Key(Key::Home) => {
                        model.move_selection(isize::MIN / 2);
                        EventResult::Consumed(None)
                    },

                    Event::Key(Key::End) => {
                        model.move_selection(isize::MAX / 2);
                        EventResult::Consumed(None)
                    },

                    Event::Key(Key::Left) | Event::Key(Key::Right) => {
                        let expand
                            = event == Event::Key(Key::Right);

                        let workspace = match &model.selection {
                            Some(Selection::Workspace(name)) => Some(name.clone()),
                            Some(Selection::Task(_)) if !expand => model.selected_task().map(|task| task.workspace.clone()),
                            _ => None,
                        };

                        if let Some(workspace) = workspace {
                            if model.collapsed.contains(&workspace) == expand {
                                model.toggle_workspace(&workspace);
                            }

                            model.selection = Some(Selection::Workspace(workspace));
                        }

                        EventResult::Consumed(None)
                    },

                    Event::Key(Key::Enter) => {
                        if let Some(Selection::Workspace(name)) = model.selection.clone() {
                            model.toggle_workspace(&name);
                            EventResult::Consumed(None)
                        } else {
                            EventResult::with_cb(controller::run_selected)
                        }
                    },

                    Event::Mouse { offset, position, event: MouseEvent::Press(MouseButton::Left) } => {
                        let rows
                            = model.rows();

                        let clicked = position
                            .checked_sub(offset)
                            .and_then(|position| position.y.checked_sub(LIST_HEADER_HEIGHT))
                            .map(|y| y + self.offset)
                            .and_then(|index| rows.get(index));

                        match clicked {
                            Some(row @ Row::Workspace { name, .. }) => {
                                let name = name.clone();
                                model.select_row(row);
                                model.toggle_workspace(&name);
                            },

                            Some(row) => {
                                model.select_row(row);
                            },

                            None => {},
                        }

                        EventResult::Consumed(None)
                    },

                    Event::Mouse { event: MouseEvent::WheelUp, .. } => {
                        self.offset = self.offset.saturating_sub(3);
                        return EventResult::Consumed(None);
                    },

                    Event::Mouse { event: MouseEvent::WheelDown, .. } => {
                        let rows = model.rows().len();
                        self.offset = (self.offset + 3).min(rows.saturating_sub(self.visible_rows()));
                        return EventResult::Consumed(None);
                    },

                    _ => EventResult::Ignored,
                }
            }
        };

        if result.is_consumed() {
            self.scroll_to_selection();
        }

        result
    }
}

/// The selected task: its status, and the runs to pick the output from.
pub struct DetailView {
    model: SharedModel,
    colors: Colors,
}

pub const DETAIL_HEIGHT: usize = 4;

impl DetailView {
    pub fn new(model: SharedModel, colors: Colors) -> Self {
        Self {model, colors}
    }
}

impl View for DetailView {
    fn draw(&self, printer: &Printer) {
        let model
            = lock(&self.model);

        let c
            = &self.colors;

        let width
            = printer.size.x;

        let now
            = now_ms();

        printer.with_style(c.text(c.line), |printer| {
            printer.print_hline((0, DETAIL_HEIGHT - 1), width, "─");
        });

        let Some(key) = model.selected_key().map(str::to_string) else {
            let text = StyledString::styled(" Select a task to see its output. Its runs show up here live, wherever they're started from.", c.text(c.mute));
            print_clipped(printer, 0, 1, &text, width);
            return;
        };

        let task
            = model.selected_task();

        let run
            = model.current_run();

        // Name and status
        let (workspace, task_name)
            = key.rsplit_once(':').unwrap_or(("", &key));

        let mut title
            = StyledString::new();

        title.append_styled(format!(" {}:", workspace), c.text(c.mute));
        title.append_styled(task_name.to_string(), c.bold(c.fg));
        title.append_styled("  ", c.text(c.fg));

        let status
            = run.map(|run| run.status);

        title.append_styled(format!("{} {}", status_glyph(status, tick()), status.map_or("idle", |status| status.label())), c.bold(c.status(status)));

        if let Some(run) = run {
            if let Some(signal) = run.signal {
                title.append_styled(format!(" · signal {}", signal), c.text(c.danger));
            } else if let (Some(code), false) = (run.exit_code, run.exit_code == Some(0)) {
                title.append_styled(format!(" · exit {}", code), c.text(c.danger));
            }
        }

        if task.is_some_and(|task| task.is_long_lived) {
            title.append_styled("  ∞ long-lived", c.text(c.mute));
        }

        if task.is_none() {
            title.append_styled("  no longer declared", c.text(c.warning));
        }

        print_clipped(printer, 0, 0, &title, width);

        // Details of the run
        let mut meta
            = StyledString::new();

        match run {
            None => {
                meta.append_styled(" Didn't run yet. ", c.text(c.mute));
                meta.append_styled("enter", c.bold(c.dim));
                meta.append_styled(" runs it.", c.text(c.mute));
            },

            Some(run) => {
                let started
                    = run.started_at.unwrap_or(run.created_at);

                let mut parts
                    = vec![];

                if run.status.is_active() && run.started_at.is_none() {
                    parts.push(format!("queued {}", format_relative(run.created_at, now)));
                } else if run.started_at.is_none() {
                    parts.push(format!("ended {} before it started", format_relative(run.ended_at.unwrap_or(started), now)));
                } else {
                    parts.push(format!("started {}", format_clock(started)));
                    parts.push(format_duration(run.duration(now)));
                }

                if let Some(pid) = run.pid {
                    parts.push(format!("pid {}", pid));
                }

                parts.push(format!("ctx {}", short_context_id(&run.task_id.context_id)));

                meta.append_styled(format!(" {}", parts.join(" · ")), c.text(c.mute));
            },
        }

        print_clipped(printer, 0, 1, &meta, width);

        // The runs
        let runs: Vec<_>
            = model.runs_of(&key).collect();

        if !runs.is_empty() {
            let mut tabs
                = StyledString::new();

            let following
                = model.is_following();

            tabs.append_styled(" ", c.text(c.mute));
            tabs.append_styled(" ↓ latest ", if following {c.on(c.status_fg, c.status_bg)} else {c.text(c.dim)});
            tabs.append_styled("  ", c.text(c.mute));

            let total
                = runs.len();

            for (index, candidate) in runs.iter().take(8).enumerate() {
                let is_current
                    = !following && run.is_some_and(|run| run.id == candidate.id);

                let style = if is_current {
                    c.on(c.fg, c.selected)
                } else {
                    c.text(c.mute)
                };

                tabs.append_styled(" ", style);
                tabs.append_styled(status_glyph(Some(candidate.status), 0), style.combine(c.text(c.status(Some(candidate.status)))));
                tabs.append_styled(format!(" #{} {} ", total - index, format_clock(candidate.created_at)), style);
                tabs.append_styled(" ", c.text(c.mute));
            }

            print_clipped(printer, 0, 2, &tabs, width);
        }
    }

    fn required_size(&mut self, constraint: Vec2) -> Vec2 {
        Vec2::new(constraint.x, DETAIL_HEIGHT)
    }
}

/// The bar at the bottom: the keys, and the last message.
pub struct FooterView {
    model: SharedModel,
    colors: Colors,
}

impl FooterView {
    pub fn new(model: SharedModel, colors: Colors) -> Self {
        Self {model, colors}
    }
}

const MESSAGE_DURATION_MS: u64 = 6_000;

impl View for FooterView {
    fn draw(&self, printer: &Printer) {
        let model
            = lock(&self.model);

        let c
            = &self.colors;

        let bar
            = c.status_bar();

        fill_row(printer, 0, bar);

        let editing
            = model.editing_filter;

        // The keys that always show, and the others in the order they're
        // dropped from the end when the terminal is too narrow for them all
        type Keys<'a> = &'a [(&'a str, &'a str)];

        let (keys, always): (Keys, Keys) = if editing {
            (&[("↑↓", "select"), ("enter", "done")], &[("type", "filter"), ("esc", "clear")])
        } else {
            (&[("↵", "run"), ("s", "stop"), ("r", "restart"), ("/", "filter"), ("[ ]", "runs"), ("h", "history"), ("tab", "output")], &[("?", "help"), ("q", "quit")])
        };

        let hint = |key: &str, label: &str| {
            let mut hint
                = StyledString::new();

            hint.append_styled(format!(" {}", key), bar.combine(cursive::style::Effect::Bold));
            hint.append_styled(format!(" {} ", label), bar);
            hint
        };

        let mut message
            = StyledString::new();

        if let Some((tone, text, at)) = &model.message
            && now_ms().saturating_sub(*at) < MESSAGE_DURATION_MS {
            let glyph = match tone {
                Tone::Info => "●",
                Tone::Success => "✓",
                Tone::Danger => "✕",
            };

            message.append_styled(format!("{} {} ", glyph, text), bar.combine(cursive::style::Effect::Bold));
        }

        let message_width
            = message.width().min(printer.size.x / 2);

        let available
            = printer.size.x.saturating_sub(message_width + 1);

        let tail: Vec<StyledString>
            = always.iter().map(|(key, label)| hint(key, label)).collect();

        let mut used
            = tail.iter().map(StyledString::width).sum::<usize>();

        let mut hints
            = StyledString::new();

        for (key, label) in keys {
            let candidate
                = hint(key, label);

            if used + candidate.width() > available {
                break;
            }

            used += candidate.width();
            hints.append(candidate);
        }

        if editing {
            // "type filter" reads first
            let mut ordered
                = StyledString::new();

            for part in tail {
                ordered.append(part);
            }

            ordered.append(hints);
            hints = ordered;
        } else {
            for part in tail {
                hints.append(part);
            }
        }

        print_clipped(printer, 0, 0, &hints, available);
        print_clipped(printer, printer.size.x - message_width, 0, &message, message_width);
    }

    fn required_size(&mut self, constraint: Vec2) -> Vec2 {
        Vec2::new(constraint.x, 1)
    }
}
