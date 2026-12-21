//! Glue between the model and the views: builds the layout, and binds the
//! keys that act on the whole interface.

use cursive::event::{Event, Key};
use cursive::traits::{Nameable, Resizable};
use cursive::views::LinearLayout;
use cursive::Cursive;

use crate::tui::lock;
use crate::tui::theme::Colors;

use super::model::{Cell, Column, Model, Outcome};
use super::views::{FooterView, HeaderView, ListView, PromptView, SharedModel};

const LIST_VIEW: &str = "upgrades";

struct App {
    model: SharedModel,
}

/// Runs `f` on the model.
pub fn with_model<R>(siv: &mut Cursive, f: impl FnOnce(&mut Model) -> R) -> Option<R> {
    let model
        = siv.user_data::<App>()?.model.clone();

    let result
        = f(&mut lock(&model));

    Some(result)
}

pub fn install(siv: &mut Cursive, model: SharedModel, colors: Colors) {
    let layout = LinearLayout::vertical()
        .child(HeaderView::new(model.clone(), colors))
        .child(PromptView::new(colors))
        .child(ListView::new(model.clone(), colors).with_name(LIST_VIEW).full_height())
        .child(FooterView::new(model.clone(), colors));

    siv.add_fullscreen_layer(layout);
    siv.set_user_data(App {model});

    let _ = siv.focus_name(LIST_VIEW);

    siv.set_on_pre_event(Event::CtrlChar('c'), abort);
    siv.add_global_callback(Key::Esc, abort);
    siv.add_global_callback('q', abort);

    siv.add_global_callback(Key::Enter, |siv| finish(siv, Outcome::Install));

    siv.add_global_callback('c', |siv| { with_model(siv, |model| model.select_all(Column::Current)); });
    siv.add_global_callback('r', |siv| { with_model(siv, |model| model.select_all(Column::Range)); });
    siv.add_global_callback('l', |siv| { with_model(siv, |model| model.select_all(Column::Latest)); });
}

fn finish(siv: &mut Cursive, outcome: Outcome) {
    with_model(siv, |model| model.outcome = Some(outcome));
    siv.quit();
}

pub fn abort(siv: &mut Cursive) {
    finish(siv, Outcome::Abort);
}

/// Shows what a row resolved to.
pub fn set_cells(siv: &mut Cursive, index: usize, range_cell: Cell, latest_cell: Cell) {
    with_model(siv, |model| model.set_cells(index, range_cell, latest_cell));
}
