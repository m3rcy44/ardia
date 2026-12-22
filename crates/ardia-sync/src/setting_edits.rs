use std::collections::VecDeque;
use std::sync::Arc;
use std::time::{Duration, Instant};

use super::{SyncEngine, choices, summary};

pub const SETTING_EDITS_REFUSED: &str = "sync_setting_edits_refused";

type SettingEdit = Box<dyn FnOnce(&SyncEngine) -> bool + Send>;
type SettingPreview = Box<dyn Fn(&mut summary::Published) + Send>;

#[derive(Default)]
pub(super) struct SettingEdits {
    pub(super) queue: VecDeque<(Option<SettingEdit>, SettingPreview)>,
    pub(super) draining: bool,
    without_thread: bool,
    pub(super) looping: bool,
    pub(super) saved: u64,
}

const SETTING_EDITS_WAIT: Duration = Duration::from_secs(10);

impl SyncEngine {
    pub(super) fn queue_setting_edit(
        self: &Arc<Self>,
        preview: impl Fn(&mut summary::Published) + Send + 'static,
        edit: impl FnOnce(&SyncEngine, Option<choices::ChoiceAck>) -> bool + Send + 'static,
        ack: Option<choices::ChoiceAck>,
    ) {
        let consent = ardia_telemetry::counts::consent_in_scope();
        let edit = move |engine: &SyncEngine| {
            let landed = edit(engine, ack);
            if !landed {
                ardia_telemetry::counts::add_for(consent.as_ref(), SETTING_EDITS_REFUSED, 1);
            }
            landed
        };
        let start = {
            let mut edits = self.setting_edits.lock();
            preview(&mut self.published.lock());
            edits
                .queue
                .push_back((Some(Box::new(edit)), Box::new(preview)));
            if edits.queue.len() > 1 {
                ardia_telemetry::counts::count("sync_setting_edits_queued_behind");
            }
            let retry = std::mem::take(&mut edits.without_thread);
            !std::mem::replace(&mut edits.draining, true) || retry
        };
        self.notify_sink();
        if !start {
            return;
        }
        if let Err(problem) = self.spawn_setting_edits() {
            log::warn!("[sync] the sync setting waits for the next sync to be saved: {problem}");
            self.setting_edits.lock().without_thread = true;
            self.schedule(Duration::ZERO);
        }
    }

    pub(super) fn drain_edits_without_thread(&self) {
        let waiting = std::mem::take(&mut self.setting_edits.lock().without_thread);
        if waiting {
            self.drain_setting_edits();
        }
    }

    pub(super) fn wake_for_edits_without_thread(&self) {
        let waiting = self.setting_edits.lock().without_thread;
        if waiting {
            self.schedule(Duration::ZERO);
        }
    }

    pub(super) fn setting_edits_underway(&self) -> bool {
        let edits = self.setting_edits.lock();
        edits.draining && (edits.looping || !edits.without_thread)
    }

    pub(super) fn setting_edits_ended(&self) -> bool {
        let ended = !self.setting_edits.lock().draining;
        if !ended {
            log::warn!("[sync] a sync setting wasn't saved before the quit's time was up");
        }
        ended
    }

    pub(crate) fn save_edits_as_the_loop_ends(&self) {
        self.drain_edits_without_thread();
        self.setting_edits.lock().looping = false;
    }

    fn spawn_setting_edits(self: &Arc<Self>) -> std::io::Result<()> {
        #[cfg(test)]
        if self.hooks.lock().settings_thread_refused {
            return Err(std::io::Error::other("no thread"));
        }
        let me = self.clone();
        std::thread::Builder::new()
            .name("ardia-sync-settings".into())
            .spawn(ardia_platform::scheduling::background(move || {
                me.drain_setting_edits()
            }))
            .map(|_| ())
    }

    fn drain_setting_edits(&self) {
        loop {
            let edit = {
                let mut edits = self.setting_edits.lock();
                match edits.queue.front_mut() {
                    Some((edit, _)) => edit.take(),
                    None => {
                        edits.draining = false;
                        self.setting_edits_settled.notify_all();
                        return;
                    }
                }
            };
            #[cfg(test)]
            let held = self.hooks.lock().setting_edit_held.take();
            #[cfg(test)]
            held.into_iter().for_each(|held| held());
            if let Some(edit) = edit {
                let _ = edit(self);
            }
            {
                let mut edits = self.setting_edits.lock();
                edits.queue.pop_front();
                edits.saved += 1;
            }
            self.publish(None);
        }
    }

    pub(super) fn setting_edits_saved(&self) -> bool {
        let deadline = Instant::now() + SETTING_EDITS_WAIT;
        let mut edits = self.setting_edits.lock();
        while edits.draining {
            if self
                .setting_edits_settled
                .wait_until(&mut edits, deadline)
                .timed_out()
            {
                return !edits.draining;
            }
        }
        true
    }
}
