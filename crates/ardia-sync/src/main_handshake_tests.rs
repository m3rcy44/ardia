use std::sync::mpsc;
use std::sync::{Arc, Weak};
use std::thread::{self, ThreadId};
use std::time::{Duration, Instant};

use ardia_engine::SecretValue;
use ardia_state::actions::{Action, ActionError, Outcome};
use ardia_state::settings::SettingsPatch;
use ardia_state::{BrowserStore, ProfileId};
use parking_lot::Mutex;
use serde_json::{Value, json};

use super::SyncEngine;
use super::adapters::DeviceDetails;
use super::host::{MainJob, MainThread};
use super::keys::FileKeyStore;
use super::store::RealFs;
use super::tests::{fresh_store, mac, pstr, tmp};
use super::vault::PlainFolders;

struct MainQueue {
    store: Arc<BrowserStore>,
    thread: ThreadId,
    jobs: Mutex<mpsc::Sender<MainJob>>,
}

impl MainThread for MainQueue {
    fn is_shutting_down(&self) -> bool {
        false
    }

    fn on_main_thread(&self) -> bool {
        thread::current().id() == self.thread
    }

    fn post(&self, job: MainJob) {
        let _ = self.jobs.lock().send(job);
    }

    fn store(&self) -> &BrowserStore {
        &self.store
    }

    fn dispatch_action(&self, action: Action) -> Result<Outcome, ActionError> {
        self.store.dispatch(action)
    }

    fn profile_open(&self, _: &ProfileId) -> bool {
        false
    }

    fn history_ready(&self, _: &ProfileId) -> bool {
        false
    }

    fn bookmarks_read(&self, _: &str) -> bool {
        true
    }

    fn data_dir(&self) -> Option<std::path::PathBuf> {
        None
    }

    fn call(&self, _: &ProfileId, _: &str, _: Value, _: mpsc::SyncSender<Option<Value>>) -> bool {
        false
    }

    fn call_secret(
        &self,
        _: &ProfileId,
        _: &str,
        _: Value,
        _: mpsc::SyncSender<Option<SecretValue>>,
    ) -> bool {
        false
    }
}

#[test]
fn a_sync_setting_without_a_thread_never_waits_for_a_cycle_that_waits_for_main() {
    let folder = tmp();
    let path = pstr(folder.path());
    let sender = mac("Sender");
    sender.engine.turn_on(&path).unwrap();
    sender.cycles(1);

    let data = tmp();
    let store = fresh_store("Receiver");
    let (post, posted) = mpsc::channel();
    let main = Arc::new(MainQueue {
        store: store.clone(),
        thread: thread::current().id(),
        jobs: Mutex::new(post),
    });
    let weak: Weak<dyn MainThread> = {
        let shared: Arc<dyn MainThread> = main.clone();
        Arc::downgrade(&shared)
    };
    let receiver = SyncEngine::with_fs(
        data.path(),
        true,
        store.clone(),
        Some(weak),
        Box::new(FileKeyStore::new(data.path())),
        Arc::new(PlainFolders),
        "Receiver".to_owned(),
        DeviceDetails::default(),
        Arc::new(RealFs),
    );
    receiver.prepare();
    let run_main_jobs = || {
        while let Ok(job) = posted.try_recv() {
            job(main.as_ref());
        }
    };
    receiver.enter_phrase(&path, &sender.words()).unwrap();
    for _ in 0..2 {
        receiver.run_cycle_now(false, false);
        run_main_jobs();
        sender.cycles(1);
    }
    sender
        .store
        .dispatch(Action::UpdateSettings {
            patch: SettingsPatch::new().set("searchEngine", "duckduckgo"),
            from_sync: false,
        })
        .unwrap();
    sender.cycles(1);
    let arrived = || store.snapshot().settings.get("searchEngine") == Some(json!("duckduckgo"));
    assert!(!arrived());

    let cycling = receiver.clone();
    let cycle = thread::spawn(move || cycling.run_cycle_now(false, false));
    let waiting = loop {
        let job = posted
            .recv_timeout(Duration::from_secs(60))
            .expect("the cycle asks the main thread for something");
        if receiver.inner.try_lock().is_none() {
            break job;
        }
        job(main.as_ref());
    };
    receiver.hooks.lock().settings_thread_refused = true;
    receiver.queue_type_synced("history", false);
    waiting(main.as_ref());
    let finish = |cycle: thread::JoinHandle<()>| {
        while !cycle.is_finished() {
            if let Ok(job) = posted.recv_timeout(Duration::from_millis(5)) {
                job(main.as_ref());
            }
        }
        cycle.join().unwrap();
    };
    finish(cycle);
    assert!(
        arrived(),
        "the cycle gave up on the main thread, which was waiting for the cycle"
    );
    assert_ne!(history_synced(&receiver), Some(false));
    let cycling = receiver.clone();
    finish(thread::spawn(move || cycling.run_cycle_now(false, false)));
    assert_eq!(
        history_synced(&receiver),
        Some(false),
        "the next cycle saves the setting"
    );
}

fn history_synced(engine: &SyncEngine) -> Option<bool> {
    engine.doc.lock().types.get("history").copied()
}

#[test]
fn a_sync_setting_without_a_thread_is_saved_by_the_sync_loop_as_it_ends() {
    let folder = tmp();
    let only = mac("Only");
    only.engine.turn_on(&pstr(folder.path())).unwrap();
    only.cycles(1);
    let (entered, inside) = mpsc::channel();
    let (gave_up, never_quit) = mpsc::channel();
    let quitting = Arc::downgrade(&only.engine);
    let entered = Mutex::new(Some(entered));
    only.engine.hooks.lock().cycle_began = Some(Arc::new(move |_| {
        let Some(entered) = entered.lock().take() else {
            return;
        };
        entered.send(()).unwrap();
        let limit = Instant::now() + Duration::from_secs(60);
        while quitting
            .upgrade()
            .is_some_and(|engine| !engine.schedule.lock().stop)
        {
            if Instant::now() > limit {
                let _ = gave_up.send(());
                return;
            }
            thread::sleep(Duration::from_millis(1));
        }
    }));
    only.engine.start_loop();
    assert!(only.engine.sync_now());
    inside.recv_timeout(Duration::from_secs(60)).unwrap();
    only.engine.hooks.lock().settings_thread_refused = true;
    only.engine.queue_type_synced("history", false);
    assert!(only.engine.shutdown_within(Duration::from_secs(60)));
    assert!(
        never_quit.try_recv().is_err(),
        "the setting waited for the cycle, so the quit never began while it ran"
    );
    assert_eq!(history_synced(&only.engine), Some(false));
}

#[test]
fn a_quit_never_waits_past_its_deadline_for_a_sync_setting_without_a_thread() {
    for loop_runs in [false, true] {
        let folder = tmp();
        let only = mac("Only");
        only.engine.turn_on(&pstr(folder.path())).unwrap();
        only.cycles(1);
        only.engine.hooks.lock().settings_thread_refused = true;
        only.engine.queue_type_synced("history", false);
        let held = only.engine.inner.lock();
        if loop_runs {
            only.engine.start_loop();
        }
        let (ended, end) = mpsc::channel();
        let quitting = only.engine.clone();
        let quit = thread::spawn(move || {
            let _ = ended.send(quitting.shutdown_within(Duration::from_millis(200)));
        });
        let saved = end.recv_timeout(Duration::from_secs(20));
        drop(held);
        quit.join().unwrap();
        assert_eq!(
            saved,
            Ok(false),
            "the quit ends while the lock is held and says it isn't saved, loop: {loop_runs}"
        );
    }
}

#[test]
fn a_later_sync_setting_that_gets_a_thread_saves_the_one_before_it() {
    let folder = tmp();
    let only = mac("Only");
    only.engine.turn_on(&pstr(folder.path())).unwrap();
    only.cycles(1);
    only.engine.hooks.lock().settings_thread_refused = true;
    only.engine.queue_type_synced("history", false);
    only.engine.hooks.lock().settings_thread_refused = false;
    only.engine.queue_type_synced("bookmarks", false);
    assert!(only.engine.setting_edits_saved());
    let doc = only.engine.doc.lock();
    assert_eq!(doc.types.get("history"), Some(&false));
    assert_eq!(doc.types.get("bookmarks"), Some(&false));
}

#[test]
fn a_sync_setting_without_a_thread_is_saved_after_sync_is_turned_off() {
    let folder = tmp();
    let only = mac("Only");
    only.engine.turn_on(&pstr(folder.path())).unwrap();
    only.cycles(1);
    only.engine.hooks.lock().settings_thread_refused = true;
    let choosing = Arc::downgrade(&only.engine);
    only.engine.hooks.lock().retired = Some(Arc::new(move || {
        if let Some(engine) = choosing.upgrade() {
            engine.queue_type_synced("history", false);
        }
    }));
    only.engine.stop_checked(false).unwrap();
    assert!(
        only.engine.schedule.lock().due.is_some(),
        "the setting still has a cycle coming to save it"
    );
    only.engine.start_loop();
    assert!(only.engine.setting_edits_saved());
    assert_eq!(history_synced(&only.engine), Some(false));
}
