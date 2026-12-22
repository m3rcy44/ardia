use std::sync::{Arc, mpsc};
use std::time::Instant;

use parking_lot::Mutex;

use super::FolderWatcher;

impl FolderWatcher {
    pub fn stop_by(self: Arc<Self>, deadline: Instant) -> bool {
        let handed = Arc::new(Mutex::new(Some(self)));
        let taken = Arc::clone(&handed);
        let (stopped, finished) = mpsc::sync_channel(1);
        let started = crate::counted::thread_under(
            "ardia-folder-watch-stop",
            crate::counted::token(),
            move || {
                let watcher = taken.lock().take();
                if let Some(watcher) = watcher {
                    watcher.stop();
                }
                let _ = stopped.send(());
            },
        );
        if let Err(problem) = started {
            log::warn!("[watch] a folder watcher is left running until Ardia ends: {problem}");
            let watcher = handed.lock().take();
            std::mem::forget(watcher);
            return false;
        }
        let left = deadline.saturating_duration_since(Instant::now());
        !left.is_zero() && finished.recv_timeout(left).is_ok()
    }
}
