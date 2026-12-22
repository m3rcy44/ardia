use std::sync::mpsc::{self, SyncSender};
use std::sync::{Arc, Weak};
use std::time::Duration;

use serde_json::{Map, Value};

use super::{CaptureOptions, Client, Consent, Msg};

#[derive(Default)]
pub(super) struct History {
    generation: u64,
    last_identity_reset: u64,
    clearing: usize,
}

#[derive(Default)]
pub(super) struct Clears {
    asked: u64,
    waiting: Vec<SyncSender<()>>,
}

pub(crate) struct Reset<'a>(&'a Client);

impl Reset<'_> {
    pub(crate) fn replace_install_id(&self) -> String {
        self.0.rotate_install_id()
    }
}

impl Drop for Reset<'_> {
    fn drop(&mut self) {
        self.0.history.write().clearing -= 1;
    }
}

impl Client {
    pub fn clear_local(&self) {
        if let Some(done) = self.enqueue_local_clear() {
            let _ = done.recv_timeout(Duration::from_secs(2));
        }
    }

    pub(super) fn enqueue_local_clear(&self) -> Option<mpsc::Receiver<()>> {
        let _pause = self.changing_history(false);
        let (ack, done) = mpsc::sync_channel(1);
        {
            let mut clears = self.clears.lock();
            clears.asked += 1;
            clears.waiting.push(ack);
        }
        self.wake().then_some(done)
    }

    pub(super) fn deliver_local(&self, day: String, line: String) {
        self.deliver(Msg::Local {
            day,
            line,
            after_clears: self.local_clears(),
        });
    }

    pub(super) fn local_clears(&self) -> u64 {
        self.clears.lock().asked
    }

    pub fn replace_install_id(&self) -> String {
        self.resetting_identity().replace_install_id()
    }

    pub(crate) fn resetting_identity(&self) -> Reset<'_> {
        self.changing_history(true)
    }

    fn changing_history(&self, reset_identity: bool) -> Reset<'_> {
        let mut history = self.history.write();
        history.generation += 1;
        if reset_identity {
            history.last_identity_reset = history.generation;
        }
        history.clearing += 1;
        Reset(self)
    }

    pub(super) fn event_delivery(
        &self,
        deferred: Option<Delivery>,
        sharing: bool,
    ) -> (Option<String>, Delivery) {
        let saved = self.saved.lock();
        let mut delivery = deferred.unwrap_or_else(|| Delivery {
            local: true,
            watch: saved.watch_report_now(crate::ids::now_ms()),
        });
        if !sharing {
            delivery.watch = None;
        }
        (saved.install_id(), delivery)
    }
}

impl super::Worker {
    pub(super) fn carry_out_clears(&mut self) {
        let waiting = std::mem::take(&mut self.client.clears.lock().waiting);
        if waiting.is_empty() {
            return;
        }
        self.local.clear();
        for ack in waiting {
            let _ = ack.send(());
        }
    }

    pub(super) fn record_local(&mut self, day: String, line: String, after_clears: u64) {
        self.carry_out_clears();
        if after_clears == self.client.local_clears() {
            self.local.record(day, line);
        }
    }
}

pub(super) struct Delivery {
    pub(super) local: bool,
    pub(super) watch: Option<String>,
}

pub struct DeferredCapture {
    client: Weak<Client>,
    generation: u64,
    consent: Option<Consent>,
}

impl DeferredCapture {
    pub fn try_current() -> Option<Self> {
        crate::scope::here(|scope| {
            let current = scope.client.try_read()?;
            let client = current.as_ref()?;
            let history = client.history.try_read()?;
            if history.clearing != 0 {
                return None;
            }
            Some(Self {
                client: Arc::downgrade(client),
                generation: history.generation,
                consent: crate::consent::try_consent_now(),
            })
        })
    }

    pub fn at_frame(self, at: i64) -> impl FnOnce(&'static str, &Map<String, Value>) + Send {
        let watch = self.client.upgrade().and_then(|client| {
            let saved = client.saved.try_lock()?;
            if saved.number("watchStartedAt")? > at
                || saved.epoch().as_deref() != Some(self.consent.as_ref()?.epoch())
            {
                return None;
            }
            saved.watch_report_now(at)
        });
        move |event, props| self.capture(event, props, at, watch)
    }

    fn capture(
        self,
        event: &'static str,
        props: &Map<String, Value>,
        at: i64,
        watch: Option<String>,
    ) {
        let Some(client) = self.client.upgrade() else {
            return;
        };
        let history = client.history.read();
        if self.generation < history.last_identity_reset {
            return;
        }
        client.scope.run(|| {
            client.capture_event(
                event,
                props,
                self.consent.as_ref(),
                CaptureOptions {
                    at: Some(at),
                    ..Default::default()
                },
                Some(Delivery {
                    local: self.generation == history.generation,
                    watch,
                }),
            );
        });
    }
}
