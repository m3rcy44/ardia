use std::path::Path;
use std::sync::mpsc::sync_channel;
use std::time::{Duration, Instant};

use ardia_fs::durable::Ended;
use ardia_state::BrowserStore;
use ardia_state::settled::Settled;

use super::AppCoordinator;

#[cfg(test)]
mod tests;

const SAVE_LIMIT: Duration = Duration::from_secs(2);
const LEFT_FOR_THE_REST: Duration = Duration::from_secs(1);

pub(crate) fn finish_session(store: &BrowserStore) -> bool {
    store.flush_before_quit(SAVE_LIMIT)
}

fn state_files_saved(folder: Option<&Path>, limit: Duration) -> bool {
    folder.is_none_or(|folder| ardia_fs::durable::flush_folder(folder, limit))
}

pub(super) fn finish(store: &BrowserStore, folder: Option<&Path>) -> bool {
    finish_after(store, folder, Duration::ZERO)
}

fn left_after(waited: Duration) -> Duration {
    (SAVE_LIMIT * 2).saturating_sub(waited)
}

pub(super) fn finish_after(store: &BrowserStore, folder: Option<&Path>, waited: Duration) -> bool {
    let started = Instant::now();
    let session = store.flush_before_quit(left_after(waited).min(SAVE_LIMIT));
    let state_files = state_files_saved(
        folder,
        left_after(waited + started.elapsed()).min(SAVE_LIMIT),
    );
    session && state_files
}

fn start(store: &BrowserStore, folder: Option<&Path>) -> bool {
    let session = store.flush_before_quit(Duration::ZERO);
    let state_files = state_files_saved(folder, Duration::ZERO);
    session && state_files
}

fn finish_or_warn(store: &BrowserStore, folder: Option<&Path>) {
    if !finish(store, folder) {
        log::warn!("the session didn't finish saving before quitting");
    }
}

pub(super) fn then_answer(app: &AppCoordinator, id: u64) {
    let folder = app.config.data_dir.clone();
    if start(&app.store, folder.as_deref()) {
        return app.answer_saved_quit(id);
    }
    let store = app.store.clone();
    let me = app.weak();
    let own_folder = folder.clone();
    let waiting =
        crate::counted::thread_under("ardia-quit-save", crate::counted::token(), move || {
            finish_or_warn(&store, own_folder.as_deref());
            if let Some(app) = me.upgrade() {
                app.post(move |app| app.answer_saved_quit(id));
            }
        });
    if let Err(problem) = waiting {
        log::warn!("the quit waits for the session on the main thread: {problem}");
        finish_or_warn(&app.store, folder.as_deref());
        app.answer_saved_quit(id);
    }
}

fn save_everything_by(app: &AppCoordinator, deadline: Instant) -> bool {
    let left = || deadline.saturating_duration_since(Instant::now());
    app.store.flush_before_quit(left());
    app.flush_all_deferred_visits();
    let session = app.store.flush_before_quit(left());
    let state_files = state_files_saved(app.config.data_dir.as_deref(), left());
    session && state_files
}

pub(super) fn before_the_session_ends(app: &AppCoordinator) {
    if app.store.is_shut_down() {
        return;
    }
    let asked = Instant::now();
    let deadline = asked + SAVE_LIMIT;
    let me = app.weak();
    let (done, answer) = sync_channel(1);
    let started =
        crate::counted::thread_under("ardia-session-save", crate::counted::token(), move || {
            if let Some(app) = me.upgrade() {
                let _ = done.send(save_everything_by(&app, deadline));
            }
        });
    let saved = match started {
        Ok(()) => answer
            .recv_timeout(deadline.saturating_duration_since(Instant::now()))
            .unwrap_or(false),
        Err(problem) => {
            log::warn!("the session is saved on the main thread: {problem}");
            finish_session(&app.store)
        }
    };
    *app.waited_for_session_end.lock() += asked.elapsed();
    if !saved {
        log::warn!("not everything was saved before the system session ends");
    }
}

pub(crate) fn end_state_files_by(app: &AppCoordinator, deadline: Instant) -> Settled {
    let Some(folder) = app.config.data_dir.as_deref() else {
        return Settled::DONE;
    };
    let ended = ardia_fs::durable::end_folder_by(folder, deadline - LEFT_FOR_THE_REST);
    Settled::of(ended != Ended::StillWriting, ended == Ended::Saved)
}
