use super::*;

struct Waiter {
    after: u64,
    told: Box<dyn FnMut(bool) + Send>,
}

#[derive(Default)]
pub(super) struct SessionWaiters {
    started: u64,
    waiting: Vec<Waiter>,
}

impl SessionWaiters {
    pub(super) fn save_started(&mut self) {
        self.started += 1;
    }
}

impl Shared {
    pub(super) fn tell_session_waiters(&self, saved: bool) {
        let (mut due, waiting): (Vec<_>, Vec<_>) = {
            let waiters = &mut self.queue.lock().session_waiters;
            let started = waiters.started;
            std::mem::take(&mut waiters.waiting)
                .into_iter()
                .partition(|waiter| waiter.after <= started)
        };
        for waiter in &mut due {
            (waiter.told)(saved);
        }
        let mut queue = self.queue.lock();
        queue.session_waiters.waiting.extend(waiting);
        if !saved {
            queue.session_waiters.waiting.extend(due);
        }
    }
}

impl BrowserStore {
    pub fn when_session_saved(&self, mut told: impl FnMut(bool) + Send + 'static) {
        if !self.shared.persists {
            return told(true);
        }
        let mut queue = self.shared.queue.lock();
        if queue.abandoned || queue.stopped {
            return;
        }
        let after = match (queue.dirty.session, queue.saving) {
            (true, _) => queue.session_waiters.started + 1,
            (false, true) => queue.session_waiters.started,
            (false, false) => {
                drop(queue);
                return told(true);
            }
        };
        queue.flush_requested += u64::from(queue.dirty.session);
        queue.session_waiters.waiting.push(Waiter {
            after,
            told: Box::new(told),
        });
        drop(queue);
        self.shared.wake.notify_one();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::windows::WindowKind;
    use std::sync::mpsc;

    const WAIT: Duration = Duration::from_secs(20);

    fn change(store: &BrowserStore) {
        store
            .dispatch(Action::OpenWindow {
                kind: WindowKind::Main,
                profile: None,
                url: None,
                frame: None,
            })
            .unwrap();
    }

    fn watch(store: &BrowserStore) -> mpsc::Receiver<bool> {
        let (told, heard) = mpsc::channel();
        store.when_session_saved(move |saved| {
            let _ = told.send(saved);
        });
        heard
    }

    #[test]
    fn a_waiter_hears_only_about_a_save_that_holds_its_change() {
        let dir = tempfile::tempdir().unwrap();
        let (store, _) =
            BrowserStore::open(DataDir::new(dir.path()), LoadOptions::default()).unwrap();
        assert_eq!(watch(&store).try_recv(), Ok(true));
        store.hold_saves();
        change(&store);
        let heard = watch(&store);
        assert!(heard.recv_timeout(Duration::from_millis(50)).is_err());
        store.release_saves();
        assert_eq!(heard.recv_timeout(WAIT), Ok(true));
        let windows = store.snapshot().windows.len();
        let (saved, _) =
            BrowserStore::open(DataDir::new(dir.path()), LoadOptions::default()).unwrap();
        assert_eq!(saved.snapshot().windows.len(), windows);
        assert!(heard.recv_timeout(WAIT).is_err());
    }

    #[test]
    fn a_failed_save_is_heard_and_the_waiter_stays_until_one_works() {
        let dir = tempfile::tempdir().unwrap();
        let (store, _) =
            BrowserStore::open(DataDir::new(dir.path()), LoadOptions::default()).unwrap();
        change(&store);
        assert!(store.flush(WAIT));
        let session = dir.path().join(crate::persistence::session::SESSION);
        std::fs::remove_file(&session).unwrap();
        std::fs::create_dir_all(session.join("in the way")).unwrap();
        change(&store);
        let heard = watch(&store);
        assert_eq!(heard.recv_timeout(WAIT), Ok(false));
        std::fs::remove_dir_all(&session).unwrap();
        store.flush_soon();
        let last = std::iter::from_fn(|| heard.recv_timeout(WAIT).ok()).last();
        assert_eq!(last, Some(true));
    }

    #[test]
    fn an_abandoned_store_never_says_saved() {
        let dir = tempfile::tempdir().unwrap();
        let (store, _) =
            BrowserStore::open(DataDir::new(dir.path()), LoadOptions::default()).unwrap();
        store.hold_saves();
        change(&store);
        let before = watch(&store);
        assert!(store.abandon_unsaved(WAIT));
        assert!(before.recv_timeout(WAIT).is_err());
        assert!(watch(&store).recv_timeout(WAIT).is_err());
    }
}
