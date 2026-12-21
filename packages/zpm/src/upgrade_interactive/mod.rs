//! A terminal interface to pick the dependencies to upgrade, built with
//! cursive like `yarn tasks ui`. It lists what the project declares (one row
//! per dependency and range), resolves the newest version each range accepts
//! and the latest release of each dependency while it's open, and lets the
//! user pick one of the three for each row.

mod controller;
mod diff;
mod model;
mod suggestions;
mod views;

use std::sync::{Arc, Mutex};

use cursive::CbSink;
use futures::future::BoxFuture;
use futures::stream::{FuturesUnordered, StreamExt};

use crate::error::Error;
use crate::tui::lock;
use crate::tui::theme::Colors;

pub use model::{build_rows, Cell, Column, Model, Outcome, Row, Suggestion};
pub use suggestions::{fetch_cells, range_modifier};

/// Resolves the Range and Latest columns of the row at the given index.
pub type CellsFuture<'a> = BoxFuture<'a, (usize, Cell, Cell)>;

/**
 * Run the interface until the user installs the upgrades they picked or
 * aborts, and return the model as they left it. The rows get resolved in
 * the meantime: the interface shows them as their resolution completes.
 */
pub async fn run(model: Model, fetches: Vec<CellsFuture<'_>>) -> Result<Model, Error> {
    let colors
        = Colors::detect();

    let model
        = Arc::new(Mutex::new(model));

    let (cb_sink_tx, cb_sink_rx)
        = tokio::sync::oneshot::channel::<CbSink>();
    let (result_tx, mut result_rx)
        = tokio::sync::oneshot::channel::<Result<(), String>>();

    // Cursive isn't Send and its loop blocks; it gets a thread of its own,
    // while the resolutions borrow what this function's caller owns
    let ui = std::thread::spawn({
        let model = model.clone();

        move || {
            let mut siv
                = cursive::crossterm();

            siv.set_theme(colors.theme());
            siv.set_fps(10);

            controller::install(&mut siv, model, colors);

            let _ = cb_sink_tx.send(siv.cb_sink().clone());

            let result
                = siv.try_run().map_err(|error| error.to_string());

            let _ = result_tx.send(result);
        }
    });

    let cb_sink
        = cb_sink_rx.await.ok();

    let mut pending: FuturesUnordered<_>
        = fetches.into_iter().collect();

    let result = loop {
        tokio::select! {
            Some((index, range_cell, latest_cell)) = pending.next(), if !pending.is_empty() => {
                if let Some(cb_sink) = &cb_sink {
                    let _ = cb_sink.send(Box::new(move |siv| controller::set_cells(siv, index, range_cell, latest_cell)));
                }
            },

            result = &mut result_rx => {
                break result.unwrap_or_else(|_| Err("the interface stopped unexpectedly".to_string()));
            },
        }
    };

    // What's still being resolved doesn't matter anymore
    drop(pending);

    let _ = ui.join();

    result.map_err(Error::UpgradeInteractiveFailed)?;

    let model
        = std::mem::take(&mut *lock(&model));

    Ok(model)
}

#[cfg(test)]
mod tests;
