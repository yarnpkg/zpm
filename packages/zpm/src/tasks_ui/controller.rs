//! Glue between the model, the views, and the daemon: builds the layout,
//! binds the keys, and keeps the output view in sync with the selected run.

use std::collections::HashSet;

use cursive::event::{Event, Key};
use cursive::traits::{Nameable, Resizable, Scrollable};
use cursive::style::ColorStyle;
use cursive::utils::markup::{ansi, StyledString};
use cursive::view::ScrollStrategy;
use cursive::views::{BoxedView, Dialog, DummyView, LinearLayout, NamedView, OnEventView, PaddedView, Panel, ScrollView, SelectView, TextView, ThemedView};
use cursive::Cursive;

use crate::daemon::{BufferedOutputLine, ContextualTaskId, TaskEvent};

use super::bridge::{Command, CommandSender};
use super::model::{format_clock, format_duration, Connection, Model, RunStatus, Tone};
use super::theme::{status_glyph, Colors};
use super::views::{Backdrop, Card, DetailView, FooterView, HeaderView, Quiet, SharedModel, TaskListView, DETAIL_HEIGHT};
use super::now_ms;

const TASKS_VIEW: &str = "tasks";
const OUTPUT_VIEW: &str = "output";
const OUTPUT_TEXT_VIEW: &str = "output-text";

type OutputScrollView = ScrollView<NamedView<TextView>>;

/// What the output view currently shows.
#[derive(Default)]
struct OutputState {
    generation: u64,
    task_id: Option<ContextualTaskId>,
    last_index: Option<u64>,
    placeholder: bool,
    requested: HashSet<ContextualTaskId>,
}

pub struct App {
    model: SharedModel,
    commands: CommandSender,
    colors: Colors,
    output: OutputState,
}

fn lock(model: &SharedModel) -> std::sync::MutexGuard<'_, Model> {
    model.lock().unwrap_or_else(|poisoned| poisoned.into_inner())
}

fn has_dialog(siv: &mut Cursive) -> bool {
    siv.screen().len() > 1
}

fn send(siv: &mut Cursive, command: Command) {
    if let Some(app) = siv.user_data::<App>() {
        let _ = app.commands.send(command);
    }
}

/// Runs `f` on the model, then brings the output view up to date.
pub fn with_model<R>(siv: &mut Cursive, f: impl FnOnce(&mut Model) -> R) -> Option<R> {
    let model
        = siv.user_data::<App>()?.model.clone();

    let result
        = f(&mut lock(&model));

    sync_output(siv);
    Some(result)
}

pub fn install(siv: &mut Cursive, model: SharedModel, commands: CommandSender, colors: Colors) {
    let screen
        = siv.screen_size();

    let list_width
        = (screen.x * 3 / 10).clamp(28, 44);

    let tasks
        = framed(colors, "Tasks", TaskListView::new(model.clone(), colors).with_name(TASKS_VIEW))
            .fixed_width(list_width);

    // The text doesn't inherit the style of the view around it (see Quiet)
    let output
        = TextView::new("")
            .style(ColorStyle::primary())
            .with_name(OUTPUT_TEXT_VIEW)
            .scrollable()
            .scroll_strategy(ScrollStrategy::StickToBottom)
            .with_name(OUTPUT_VIEW);

    let output
        = ThemedView::new(colors.scroll_theme(), Quiet::new(output, colors.panel));

    let detail = framed(colors, "Output", LinearLayout::vertical()
        .child(DetailView::new(model.clone(), colors).fixed_height(DETAIL_HEIGHT))
        .child(output.full_height()))
        .full_width();

    // The cards stand apart by their color; without colors, by their borders
    let gap
        = DummyView.fixed_width(if colors.enabled {1} else {0});

    let layout = LinearLayout::vertical()
        .child(HeaderView::new(model.clone(), colors))
        .child(LinearLayout::horizontal().child(tasks).child(gap).child(detail).full_height())
        .child(FooterView::new(model.clone(), colors));

    siv.add_fullscreen_layer(Backdrop::new(layout, colors.background));
    siv.set_user_data(App {model, commands, colors, output: OutputState::default()});

    let _ = siv.focus_name(TASKS_VIEW);

    siv.set_on_pre_event(Event::CtrlChar('c'), quit);

    siv.add_global_callback('q', |siv| {
        if has_dialog(siv) {
            siv.pop_layer();
        } else {
            quit(siv);
        }
    });

    siv.add_global_callback(Key::Esc, |siv| {
        if has_dialog(siv) {
            siv.pop_layer();
        }
    });

    let unless_dialog = |f: fn(&mut Cursive)| move |siv: &mut Cursive| {
        if !has_dialog(siv) {
            f(siv);
        }
    };

    siv.add_global_callback(Key::Enter, unless_dialog(run_selected));
    siv.add_global_callback('s', unless_dialog(stop_selected));
    siv.add_global_callback('r', unless_dialog(restart_selected));
    siv.add_global_callback('[', unless_dialog(|siv| { with_model(siv, |model| model.cycle_run(-1)); }));
    siv.add_global_callback(']', unless_dialog(|siv| { with_model(siv, |model| model.cycle_run(1)); }));
    siv.add_global_callback('l', unless_dialog(|siv| { with_model(siv, |model| model.follow_latest()); }));
    siv.add_global_callback('h', unless_dialog(show_history));
    siv.add_global_callback('?', unless_dialog(show_help));

    siv.add_global_callback('/', unless_dialog(|siv| {
        let _ = siv.focus_name(TASKS_VIEW);
        with_model(siv, |model| model.editing_filter = true);
    }));

    // Keys for the tasks that also work while the output has the focus
    siv.add_global_callback('j', unless_dialog(|siv| { with_model(siv, |model| model.move_selection(1)); }));
    siv.add_global_callback('k', unless_dialog(|siv| { with_model(siv, |model| model.move_selection(-1)); }));

    siv.add_global_callback(Event::Refresh, sync_output);

    sync_output(siv);
}

/// A card, like the ones of the web panel. Without colors, a panel with
/// borders instead; cursive draws them with the primary color, which the
/// contents use for their text, so the borders get a theme of their own, and
/// the contents get the regular theme back.
fn framed(colors: Colors, title: &str, content: impl cursive::View) -> BoxedView {
    if colors.enabled {
        return BoxedView::boxed(Card::new(content, colors.panel));
    }

    BoxedView::boxed(ThemedView::new(colors.border_theme(), Panel::new(ThemedView::new(colors.theme(), content))
        .title(title)
        .title_position(cursive::align::HAlign::Left)))
}

/// A dialog on a card of its own, raised above the others, closed with esc
/// (or the key that opened it).
fn dialog(colors: Colors, title: &str, content: impl cursive::View, toggle: char) -> impl cursive::View {
    let view: BoxedView = if colors.enabled {
        let mut heading
            = StyledString::new();

        heading.append_styled(title.to_string(), colors.bold(colors.accent));
        heading.append_styled("  esc closes", colors.text(colors.mute));

        let body = LinearLayout::vertical()
            .child(TextView::new(heading))
            .child(DummyView.fixed_height(1))
            .child(content);

        BoxedView::boxed(ThemedView::new(colors.raised_theme(), Card::new(PaddedView::lrtb(1, 1, 1, 1, body), colors.raised)))
    } else {
        BoxedView::boxed(Dialog::around(content).title(format!("{} · esc closes", title)))
    };

    OnEventView::new(view)
        .on_event(toggle, |siv| { siv.pop_layer(); })
}

pub fn quit(siv: &mut Cursive) {
    send(siv, Command::Quit);
    siv.quit();
}

pub fn run_selected(siv: &mut Cursive) {
    let command = with_model(siv, |model| {
        let task
            = model.selected_task()?.clone();

        let latest
            = model.latest_run(&super::model::task_key(&task.workspace, &task.task_name));

        if latest.is_some_and(|run| run.status.is_active()) {
            let hint
                = if task.is_long_lived {"r restarts it"} else {"s cancels it"};

            model.set_message(Tone::Info, format!("{} is running; {}", task.task_name, hint), now_ms());
            return None;
        }

        model.follow_latest();

        Some(Command::Run {workspace: task.workspace, task_name: task.task_name})
    }).flatten();

    if let Some(command) = command {
        send(siv, command);
    }
}

/// The commands that stop what the selected task runs: long-lived tasks are
/// stopped by name, regular ones by cancelling the contexts of their active
/// runs (which, for a run started by `yarn tasks run`, cancels the rest of
/// what that command runs too).
fn stop_commands(model: &mut Model) -> Option<Command> {
    let task
        = model.selected_task()?.clone();

    let key
        = super::model::task_key(&task.workspace, &task.task_name);

    let active: Vec<String>
        = model.runs_of(&key)
            .filter(|run| run.status.is_active())
            .map(|run| run.task_id.context_id.clone())
            .collect::<std::collections::BTreeSet<_>>()
            .into_iter()
            .collect();

    if active.is_empty() {
        model.set_message(Tone::Info, format!("{} isn't running", task.task_name), now_ms());
        return None;
    }

    if task.is_long_lived {
        Some(Command::StopLongLived {workspace: task.workspace, task_name: task.task_name})
    } else {
        Some(Command::CancelContexts {task_name: task.task_name, context_ids: active})
    }
}

pub fn stop_selected(siv: &mut Cursive) {
    if let Some(command) = with_model(siv, stop_commands).flatten() {
        send(siv, command);
    }
}

pub fn restart_selected(siv: &mut Cursive) {
    let commands = with_model(siv, |model| {
        let task
            = model.selected_task()?.clone();

        let key
            = super::model::task_key(&task.workspace, &task.task_name);

        let mut commands
            = vec![];

        if model.latest_run(&key).is_some_and(|run| run.status.is_active()) {
            commands.extend(stop_commands(model));
        }

        model.follow_latest();
        commands.push(Command::Run {workspace: task.workspace, task_name: task.task_name});

        Some(commands)
    }).flatten();

    for command in commands.into_iter().flatten() {
        send(siv, command);
    }
}

pub fn push_event(siv: &mut Cursive, event: TaskEvent) {
    with_model(siv, |model| model.push_event(event));
}

pub fn task_started(siv: &mut Cursive, event: TaskEvent) {
    // A task of a context we didn't see yet (a `yarn tasks run` that just
    // started): the other tasks it queued are only in the history
    let unknown = with_model(siv, |model| {
        let unknown
            = !model.has_seen_context(&event.contextual_task_id.context_id);

        model.push_event(event);
        unknown
    });

    if unknown == Some(true) {
        send(siv, Command::RefreshHistory);
    }
}

pub fn output_line(siv: &mut Cursive, task_id: ContextualTaskId, index: u64, line: String) {
    with_model(siv, |model| {
        model.push_output(&task_id, index, line);
    });
}

pub fn output_fetched(siv: &mut Cursive, task_id: ContextualTaskId, lines: Vec<BufferedOutputLine>) {
    with_model(siv, |model| {
        model.merge_output(&task_id, lines);

        // Older lines got in (or the run didn't print anything, which the
        // view can say now): the output gets rendered again
        if model.current_run().is_some_and(|run| run.task_id == task_id) {
            model.output_generation += 1;
        }
    });
}

pub fn disconnected(siv: &mut Cursive, reason: String) {
    with_model(siv, |model| {
        model.connection = Connection::Disconnected(reason);
        model.set_message(Tone::Danger, "The daemon stopped; q quits", now_ms());
    });
}

/// What tasks print, with its colors. Progress bars redraw their line with
/// carriage returns; only what they drew last is kept.
fn render_line(line: &str) -> StyledString {
    let line
        = line.trim_end_matches('\r');

    let line
        = line.rsplit('\r').next().unwrap_or(line);

    let mut styled
        = ansi::parse(line);

    styled.append_plain("\n");
    styled
}

enum OutputUpdate {
    Replace(StyledString),
    Append(StyledString),
}

/// Brings the output view in line with the run the model shows: renders it
/// from scratch when the run changed, appends the new lines otherwise, and
/// asks the daemon for what the run printed before the UI saw it.
pub fn sync_output(siv: &mut Cursive) {
    let Some(app) = siv.user_data::<App>() else {
        return;
    };

    let model_arc
        = app.model.clone();

    let model
        = lock(&model_arc);

    let colors
        = app.colors;

    let current
        = model.current_run().map(|run| (run.task_id.clone(), run.status));

    if let Some((task_id, _)) = &current
        && model.needs_fetch(task_id)
        && app.output.requested.insert(task_id.clone()) {
        let _ = app.commands.send(Command::FetchOutput(task_id.clone()));
    }

    let task_id
        = current.as_ref().map(|(task_id, _)| task_id.clone());

    let output
        = task_id.as_ref().and_then(|task_id| model.output(task_id));

    let has_lines
        = output.is_some_and(|output| !output.lines.is_empty());

    let rebuild
        = app.output.generation != model.output_generation
            || app.output.task_id != task_id
            || (app.output.placeholder && has_lines);

    let update = if rebuild {
        app.output.generation = model.output_generation;
        app.output.task_id = task_id.clone();

        match output.filter(|output| !output.lines.is_empty()) {
            Some(output) => {
                let mut content
                    = StyledString::new();

                for line in output.lines.values() {
                    content.append(render_line(line));
                }

                app.output.last_index = output.lines.last_key_value().map(|(&index, _)| index);
                app.output.placeholder = false;

                Some(OutputUpdate::Replace(content))
            },

            None => {
                let placeholder = match &current {
                    None => "",
                    Some((task_id, _)) if model.needs_fetch(task_id) => " Loading the output…",
                    Some((_, status)) if *status == RunStatus::Queued => " Waiting for its dependencies…",
                    Some((_, status)) if status.is_active() => " Waiting for output…",
                    Some(_) => " This run didn't print anything (or the daemon no longer has its output).",
                };

                app.output.last_index = None;
                app.output.placeholder = true;

                Some(OutputUpdate::Replace(StyledString::styled(placeholder, colors.text(colors.mute))))
            },
        }
    } else if let Some(output) = output {
        let mut content
            = StyledString::new();

        let start = match app.output.last_index {
            Some(index) => std::ops::Bound::Excluded(index),
            None => std::ops::Bound::Unbounded,
        };

        for (&index, line) in output.lines.range((start, std::ops::Bound::Unbounded)) {
            content.append(render_line(line));
            app.output.last_index = Some(index);
        }

        (!content.is_empty()).then_some(OutputUpdate::Append(content))
    } else {
        None
    };

    drop(model);

    match update {
        Some(OutputUpdate::Replace(content)) => {
            siv.call_on_name(OUTPUT_TEXT_VIEW, |view: &mut TextView| view.set_content(content));
            siv.call_on_name(OUTPUT_VIEW, |view: &mut OutputScrollView| {
                view.set_scroll_strategy(ScrollStrategy::StickToBottom);
            });
        },

        Some(OutputUpdate::Append(content)) => {
            siv.call_on_name(OUTPUT_TEXT_VIEW, |view: &mut TextView| view.append(content));
        },

        None => {},
    }
}

fn show_history(siv: &mut Cursive) {
    let Some(app) = siv.user_data::<App>() else {
        return;
    };

    let colors
        = app.colors;

    let model_arc
        = app.model.clone();

    let model
        = lock(&model_arc);

    let now
        = now_ms();

    let mut select
        = SelectView::<String>::new();

    for run in model.runs().iter().take(200) {
        let mut label
            = StyledString::new();

        label.append_styled(format!("{} ", status_glyph(Some(run.status), 0)), colors.text(colors.status(Some(run.status))));
        label.append_styled(format!("{:<10}", run.status.label()), colors.text(colors.status(Some(run.status))));
        label.append_styled(format!(" {}  ", format_clock(run.created_at)), colors.text(colors.mute));
        label.append_styled(format!("{:>8}  ", format_duration(run.duration(now))), colors.text(colors.dim));
        label.append_styled(run.key.clone(), colors.text(colors.fg));

        select.add_item(label, run.id.clone());
    }

    let empty
        = select.is_empty();

    drop(model);

    select.set_on_submit(|siv, run_id: &String| {
        siv.pop_layer();
        let _ = siv.focus_name(TASKS_VIEW);
        with_model(siv, |model| model.select_run(run_id));
    });

    let screen
        = siv.screen_size();

    let content: Box<dyn cursive::View> = if empty {
        Box::new(TextView::new(StyledString::styled("No run recorded yet.", colors.text(colors.mute))))
    } else {
        Box::new(select.scrollable())
    };

    let content
        = BoxedView::new(content)
            .fixed_width(screen.x.saturating_sub(10).min(98))
            .max_height(screen.y.saturating_sub(6).max(6));

    siv.add_layer(dialog(colors, "History · ↵ shows the output", content, 'h'));
}

fn show_help(siv: &mut Cursive) {
    let Some(colors) = siv.user_data::<App>().map(|app| app.colors) else {
        return;
    };

    let sections: &[(&str, &[(&str, &str)])] = &[
        ("Tasks", &[
            ("↑ ↓  j k", "select a task"),
            ("← →", "fold and unfold a workspace"),
            ("enter", "run the task"),
            ("s", "stop it (cancels the command that runs it)"),
            ("r", "restart it"),
            ("/", "filter the tasks, esc clears the filter"),
        ]),
        ("Output", &[
            ("tab", "move the focus to the output and back"),
            ("[  ]", "show the previous or next run"),
            ("l", "follow the latest run again"),
            ("pgup pgdn", "scroll the output (when it has the focus)"),
        ]),
        ("Panel", &[
            ("h", "history of the runs"),
            ("?", "this help"),
            ("q  ctrl-c", "quit (the tasks keep running)"),
        ]),
    ];

    let mut text
        = StyledString::new();

    for (index, (title, keys)) in sections.iter().enumerate() {
        if index > 0 {
            text.append_plain("\n");
        }

        text.append_styled(format!("{}\n", title.to_uppercase()), colors.bold(colors.mute));

        for (key, description) in keys.iter() {
            text.append_styled(format!("  {:<12}", key), colors.bold(colors.accent));
            text.append_styled(format!("{}\n", description), colors.text(colors.fg));
        }
    }

    siv.add_layer(dialog(colors, "Keys", TextView::new(text), '?'));
}
