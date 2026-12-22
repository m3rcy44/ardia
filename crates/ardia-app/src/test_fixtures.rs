use ardia_state::ids::IdGen;
use ardia_state::persistence::session::{LoadOptions, SessionData};
use ardia_state::{BrowserState, BrowserStore};
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};

pub(crate) fn count_wakes_on_this_thread(app: &crate::AppCoordinator) -> Arc<AtomicUsize> {
    let wakes = Arc::new(AtomicUsize::new(0));
    let counted = Arc::clone(&wakes);
    let test_thread = std::thread::current().id();
    app.set_waker(move || {
        if std::thread::current().id() == test_thread {
            counted.fetch_add(1, Ordering::SeqCst);
        }
    });
    wakes.store(0, Ordering::SeqCst);
    wakes
}

pub(crate) fn fresh_store(ids: IdGen) -> BrowserStore {
    BrowserStore::in_memory(
        BrowserState::from_session(
            SessionData::fresh(LoadOptions::default()),
            1_795_000_000_000,
        ),
        ids,
    )
}

const MOST_UPDATES_DELIVERED_AT_THE_END: usize = 10_000;

#[must_use = "window updates left waiting are delivered when this is dropped"]
pub(crate) struct AppThreads(gpui::TestDispatcher);

impl AppThreads {
    pub(crate) fn may_wake_windows(cx: &gpui::TestAppContext) -> Self {
        cx.executor().allow_parking();
        cx.executor().forbid_parking();
        Self(cx.dispatcher.clone())
    }

    fn deliver_waiting_updates(&self) -> Result<(), usize> {
        let waiting = || self.0.scheduler().pending_task_counts().0;
        for _ in 0..MOST_UPDATES_DELIVERED_AT_THE_END {
            if waiting() == 0 {
                return Ok(());
            }
            self.0.tick(false);
        }
        match waiting() {
            0 => Ok(()),
            left => Err(left),
        }
    }
}

impl Drop for AppThreads {
    fn drop(&mut self) {
        if std::thread::panicking() {
            return;
        }
        if let Err(waiting) = self.deliver_waiting_updates() {
            panic!("the test ended with {waiting} window updates still waiting");
        }
    }
}

#[cfg(test)]
mod tests {
    use std::cell::{Cell, RefCell};
    use std::rc::Rc;
    use std::task::Poll;
    use std::thread::{self, ThreadId};

    use ardia_ui::host_data::{HostLink, HostSignal, HostTopics};
    use futures::channel::oneshot;
    use gpui::TestAppContext;

    use super::AppThreads;

    struct Listening {
        _link: HostLink,
        heard: Vec<(HostTopics, ThreadId)>,
    }

    impl gpui::Render for Listening {
        fn render(
            &mut self,
            _: &mut gpui::Window,
            _: &mut gpui::Context<Self>,
        ) -> impl gpui::IntoElement {
            gpui::div()
        }
    }

    #[gpui::test]
    fn a_signal_from_an_app_thread_updates_the_window_on_its_own_thread(cx: &mut TestAppContext) {
        let _threads = AppThreads::may_wake_windows(cx);
        let signal = HostSignal::new();
        let window = cx.add_window(|window, cx| Listening {
            _link: HostLink::new(
                Some(&signal),
                HostTopics::PEOPLE,
                window,
                cx,
                |view: &mut Listening, topics, _, _| {
                    view.heard.push((topics, thread::current().id()))
                },
            ),
            heard: Vec::new(),
        });
        cx.run_until_parked();
        let heard = |cx: &mut TestAppContext| {
            window
                .update(cx, |view, _, _| view.heard.clone())
                .expect("the window is open")
        };
        thread::scope(|scope| {
            scope.spawn(|| signal.emit(HostTopics::PEOPLE));
        });
        assert!(heard(cx).is_empty(), "nothing runs on the sender's thread");
        cx.run_until_parked();
        let here = thread::current().id();
        assert_eq!(heard(cx), vec![(HostTopics::PEOPLE, here)]);
    }

    #[gpui::test(iterations = 20)]
    fn updates_from_an_app_thread_arrive_in_the_order_they_were_sent(cx: &mut TestAppContext) {
        let _threads = AppThreads::may_wake_windows(cx);
        let arrived = Rc::new(RefCell::new(Vec::new()));
        let senders: Vec<oneshot::Sender<()>> = (0..20)
            .map(|sent| {
                let (sender, receiver) = oneshot::channel();
                let arrived = Rc::clone(&arrived);
                cx.spawn(async move |_| {
                    receiver.await.expect("the sender outlives its message");
                    arrived.borrow_mut().push(sent);
                })
                .detach();
                sender
            })
            .collect();
        cx.run_until_parked();
        thread::spawn(move || {
            for sender in senders {
                sender.send(()).expect("the window still listens");
            }
        })
        .join()
        .expect("every message is sent");
        assert!(arrived.borrow().is_empty());
        cx.run_until_parked();
        assert_eq!(*arrived.borrow(), (0..20).collect::<Vec<_>>());
    }

    #[gpui::test]
    fn updates_left_at_the_end_are_delivered_or_reported(cx: &mut TestAppContext) {
        let threads = AppThreads::may_wake_windows(cx);
        let delivered = Rc::new(Cell::new(false));
        let seen = Rc::clone(&delivered);
        cx.spawn(async move |_| seen.set(true)).detach();
        assert_eq!(threads.deliver_waiting_updates(), Ok(()));
        assert!(delivered.get());

        let endless = Rc::new(Cell::new(true));
        let again = Rc::clone(&endless);
        cx.spawn(async move |_| {
            futures::future::poll_fn(|task| {
                if !again.get() {
                    return Poll::Ready(());
                }
                task.waker().wake_by_ref();
                Poll::Pending
            })
            .await;
        })
        .detach();
        assert_eq!(threads.deliver_waiting_updates(), Err(1));
        let ended = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| drop(threads)));
        endless.set(false);
        let message = ended.expect_err("the test can't pass with updates waiting");
        assert_eq!(
            message.downcast_ref::<String>().map(String::as_str),
            Some("the test ended with 1 window updates still waiting")
        );
    }
}
