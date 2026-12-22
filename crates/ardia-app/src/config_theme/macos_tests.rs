use std::sync::Arc;
use std::sync::mpsc::{Receiver, Sender, channel};
use std::time::{Duration, Instant};

use crate::config_theme::{CONFIG_FILE, ConfigTheme};
use crate::folder_watch::FolderWatcher;

const STUCK_AFTER: Duration = Duration::from_secs(20);

fn ends(name: &str, run: impl FnOnce() + Send + 'static) -> bool {
    let (done, finished) = channel();
    crate::counted::thread_under(name, None, move || {
        run();
        let _ = done.send(());
    })
    .unwrap();
    finished.recv_timeout(STUCK_AFTER).is_ok()
}

fn leave_a_change_waiting(theme: &Arc<ConfigTheme>, watcher: &FolderWatcher) {
    let (running, started) = channel();
    let waiting = Arc::clone(theme);
    watcher.on_its_queue(move || {
        let _ = running.send(());
        waiting.reconcile();
    });
    started.recv_timeout(STUCK_AFTER).unwrap();
}

fn theme_in(dir: &tempfile::TempDir) -> Arc<ConfigTheme> {
    let config = std::fs::canonicalize(dir.path()).unwrap();
    Arc::new(ConfigTheme::new(config, || {}))
}

#[test]
fn a_stop_while_the_watch_is_installed_never_locks_up_with_a_waiting_change() {
    let dir = tempfile::tempdir().unwrap();
    let theme = theme_in(&dir);
    let stopping = Arc::clone(&theme);
    theme.once_a_watcher_is_used(move |watcher| {
        leave_a_change_waiting(&stopping, watcher);
        stopping.stop();
    });
    let watching = Arc::clone(&theme);
    assert!(
        ends("theme-watch-install", move || watching.watch()),
        "watch() waits for a folder change that waits for watch()"
    );
    assert!(!theme.watches());
}

#[test]
fn a_stop_while_links_are_followed_never_locks_up_with_a_waiting_change() {
    let dir = tempfile::tempdir().unwrap();
    let elsewhere = tempfile::tempdir().unwrap();
    std::fs::create_dir_all(dir.path().join("themes")).unwrap();
    std::fs::write(elsewhere.path().join("dusk.json"), "{}").unwrap();
    std::os::unix::fs::symlink(
        elsewhere.path().join("dusk.json"),
        dir.path().join("themes/dusk.json"),
    )
    .unwrap();
    std::fs::write(dir.path().join(CONFIG_FILE), r#"{"theme":"dusk"}"#).unwrap();
    let theme = theme_in(&dir);

    let (release, held): (Sender<()>, Receiver<()>) = channel();
    theme.once_a_watcher_is_used(move |watcher| {
        watcher.on_its_queue(move || {
            let _ = held.recv_timeout(STUCK_AFTER);
        });
    });
    theme.watch();
    assert!(theme.watches());

    let stopping = Arc::clone(&theme);
    theme.once_a_watcher_is_used(move |watcher| {
        stopping.stop();
        release.send(()).unwrap();
        let deadline = Instant::now() + STUCK_AFTER;
        while Arc::strong_count(watcher) > 1 {
            assert!(Instant::now() < deadline, "the stop lets go of the watcher");
            std::thread::yield_now();
        }
        leave_a_change_waiting(&stopping, watcher);
    });
    let reading = Arc::clone(&theme);
    assert!(
        ends("theme-follow-links", move || {
            reading.reconcile();
        }),
        "reconcile() waits for a folder change that waits for reconcile()"
    );
    assert!(!theme.watches());
}
