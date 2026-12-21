//! Drives the interface through the puppet backend of cursive, which renders
//! into memory and takes its input from a channel.

use std::collections::BTreeMap;
use std::sync::{Arc, Mutex};

use cursive::backends::puppet::{observed::ObservedScreen, Backend};
use cursive::event::{Event, Key};
use cursive::reexports::crossbeam_channel::Receiver;
use cursive::{Cursive, CursiveRunner, Vec2};
use zpm_primitives::{Descriptor, Ident, Range};
use zpm_utils::FromFileString;

use crate::descriptor_loose::LooseResolution;
use crate::tui::lock;
use crate::tui::theme::Colors;

use super::controller;
use super::model::{Cell, Column, Model, Outcome, Row, Suggestion};

fn suggestion(name: &str, range: &str) -> Cell {
    Cell::Suggestion(Suggestion {
        range: Range::from_file_string(range).unwrap(),
        resolution: LooseResolution {
            descriptor: Descriptor::new(Ident::new(name), Range::from_file_string(range).unwrap()),
            locator: None,
        },
    })
}

fn row(name: &str, range: &str) -> Row {
    Row::new(Ident::new(name), Range::from_file_string(range).unwrap(), None)
}

fn lines(screen: &ObservedScreen) -> Vec<String> {
    (0..screen.size().y).map(|y| {
        (0..screen.size().x)
            .filter_map(|x| screen[Vec2::new(x, y)].as_ref())
            .filter_map(|cell| cell.letter.as_option().cloned())
            .collect::<String>()
            .trim_end()
            .to_string()
    }).collect()
}

struct Harness {
    siv: Cursive,
    model: Arc<Mutex<Model>>,
}

impl Harness {
    fn new(rows: Vec<Row>) -> Self {
        let model
            = Arc::new(Mutex::new(Model::new("my-project".to_string(), rows, BTreeMap::new())));

        let mut siv
            = Cursive::new();

        controller::install(&mut siv, model.clone(), Colors::detect());

        Self {siv, model}
    }

    fn runner(&mut self) -> (CursiveRunner<&mut Cursive>, Receiver<ObservedScreen>) {
        let backend
            = Backend::init(Some(Vec2::new(120, 24)));

        let frames
            = backend.stream();

        (self.siv.runner(backend), frames)
    }
}

fn render(runner: &mut CursiveRunner<&mut Cursive>, frames: &Receiver<ObservedScreen>) -> Vec<String> {
    runner.refresh();
    lines(&frames.try_iter().last().expect("The backend should have rendered a frame"))
}

fn find_line<'a>(screen: &'a [String], pattern: &str) -> &'a str {
    screen.iter()
        .find(|line| line.contains(pattern))
        .unwrap_or_else(|| panic!("Expected a line containing {:?} in:\n{}", pattern, screen.join("\n")))
}

#[test]
fn shows_the_keys_and_the_versions_of_each_dependency() {
    let mut harness = Harness::new(vec![
        row("left-pad", "^1.0.0"),
        row("no-deps", "^1.0.0"),
    ]);

    {
        let mut model
            = lock(&harness.model);

        model.set_cells(1, suggestion("no-deps", "^1.1.0"), suggestion("no-deps", "^2.0.0"));
    }

    let (mut runner, frames)
        = harness.runner();

    let screen
        = render(&mut runner, &frames);

    find_line(&screen, "Press <up>/<down> to select packages.");
    find_line(&screen, "Press <left>/<right> to select versions.");
    find_line(&screen, "Press <enter> to install.");
    find_line(&screen, "Press <ctrl+c> to abort.");

    let header
        = find_line(&screen, "Pick the packages you want to upgrade.");

    assert!(header.contains("Current") && header.contains("Range") && header.contains("Latest"), "{}", header);

    // Rows that are still being resolved show their current range
    let left_pad
        = find_line(&screen, "left-pad");

    assert!(left_pad.contains("◉ ^1.0.0"), "{}", left_pad);

    let no_deps
        = find_line(&screen, "no-deps");

    assert!(no_deps.contains("◉ ^1.0.0"), "{}", no_deps);
    assert!(no_deps.contains("◯ ^1.1.0"), "{}", no_deps);
    assert!(no_deps.contains("◯ ^2.0.0"), "{}", no_deps);

    // The columns line up with their titles
    assert_eq!(no_deps.find("◯ ^1.1.0").map(|index| no_deps[..index].chars().count()), header.find("Range").map(|index| header[..index].chars().count()));
}

#[test]
fn picks_a_version_with_the_arrows_and_installs_with_enter() {
    let mut harness = Harness::new(vec![
        row("left-pad", "^1.0.0"),
        row("no-deps", "^1.0.0"),
    ]);

    {
        let mut model
            = lock(&harness.model);

        model.set_cells(0, Cell::Empty, suggestion("left-pad", "^2.0.0"));
        model.set_cells(1, suggestion("no-deps", "^1.1.0"), suggestion("no-deps", "^2.0.0"));
    }

    let (mut runner, frames)
        = harness.runner();

    runner.on_event(Event::Key(Key::Down));
    runner.on_event(Event::Key(Key::Right));
    runner.on_event(Event::Key(Key::Right));

    let screen
        = render(&mut runner, &frames);

    let no_deps
        = find_line(&screen, "no-deps");

    assert!(no_deps.contains("◯ ^1.0.0") && no_deps.contains("◯ ^1.1.0") && no_deps.contains("◉ ^2.0.0"), "{}", no_deps);
    assert!(find_line(&screen, "upgrade selected").contains("1 upgrade selected"));

    runner.on_event(Event::Key(Key::Enter));

    assert!(!runner.is_running());

    drop(runner);

    let model
        = lock(&harness.model);

    assert_eq!(model.outcome, Some(Outcome::Install));
    assert_eq!(model.rows.iter().map(|row| row.selection).collect::<Vec<_>>(), vec![Column::Current, Column::Latest]);
}

#[test]
fn selects_a_column_on_every_row_at_once() {
    let mut harness = Harness::new(vec![
        row("left-pad", "^1.0.0"),
        row("no-deps", "^1.0.0"),
    ]);

    {
        let mut model
            = lock(&harness.model);

        model.set_cells(0, Cell::Empty, suggestion("left-pad", "^2.0.0"));
        model.set_cells(1, suggestion("no-deps", "^1.1.0"), suggestion("no-deps", "^2.0.0"));
    }

    let (mut runner, _frames)
        = harness.runner();

    runner.on_event(Event::Char('r'));
    runner.on_event(Event::Char('l'));
    runner.on_event(Event::CtrlChar('c'));

    assert!(!runner.is_running());

    drop(runner);

    let model
        = lock(&harness.model);

    assert_eq!(model.outcome, Some(Outcome::Abort));
    assert_eq!(model.rows.iter().map(|row| row.selection).collect::<Vec<_>>(), vec![Column::Latest, Column::Latest]);
}

#[test]
fn says_when_theres_nothing_to_upgrade() {
    let mut harness = Harness::new(vec![
        row("no-deps", "^2.0.0"),
    ]);

    {
        let mut model
            = lock(&harness.model);

        model.set_cells(0, Cell::Empty, Cell::Empty);
    }

    let (mut runner, frames)
        = harness.runner();

    let screen
        = render(&mut runner, &frames);

    find_line(&screen, "No upgrades found.");
    find_line(&screen, "up to date");
}

#[test]
fn tells_why_a_dependency_couldnt_be_resolved() {
    let mut harness = Harness::new(vec![
        row("no-deps", "^1.0.0"),
    ]);

    {
        let mut model
            = lock(&harness.model);

        model.set_cells(0, Cell::Failed("No candidates found for ^1.0.0".to_string()), Cell::Empty);
    }

    let (mut runner, frames)
        = harness.runner();

    let screen
        = render(&mut runner, &frames);

    assert!(find_line(&screen, "no-deps").contains("✕ failed"));
    find_line(&screen, "✕ No candidates found for ^1.0.0");
}
