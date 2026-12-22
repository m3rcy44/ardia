use std::collections::HashSet;
use std::hash::Hash;
use std::sync::Arc;
#[cfg(windows)]
use std::sync::LazyLock;
use std::sync::mpsc::sync_channel;
use std::time::Duration;

use parking_lot::Mutex;

#[cfg(windows)]
const MOST_HUNG_WINDOWS: usize = 4;
#[cfg(windows)]
pub(crate) const DRAW_WAIT: Duration = Duration::from_secs(2);

#[cfg(windows)]
static DRAWS: LazyLock<Patience<u32>> =
    LazyLock::new(|| Patience::new(MOST_HUNG_WINDOWS, DRAW_WAIT));

#[cfg(windows)]
pub(crate) fn draw_window<T: Send + 'static>(
    window: u32,
    draw: impl FnOnce() -> Option<T> + Send + 'static,
) -> Option<T> {
    DRAWS.ask(window, draw)
}

pub(crate) struct Patience<K: Copy + Eq + Hash + Send + 'static> {
    waiting: Arc<Mutex<HashSet<K>>>,
    most_waiting: usize,
    limit: Duration,
}

struct Waiting<K: Copy + Eq + Hash + Send + 'static> {
    all: Arc<Mutex<HashSet<K>>>,
    who: K,
}

impl<K: Copy + Eq + Hash + Send + 'static> Drop for Waiting<K> {
    fn drop(&mut self) {
        self.all.lock().remove(&self.who);
    }
}

impl<K: Copy + Eq + Hash + Send + 'static> Patience<K> {
    pub(crate) fn new(most_waiting: usize, limit: Duration) -> Self {
        Self {
            waiting: Arc::default(),
            most_waiting,
            limit,
        }
    }

    pub(crate) fn ask<T: Send + 'static>(
        &self,
        who: K,
        work: impl FnOnce() -> Option<T> + Send + 'static,
    ) -> Option<T> {
        let waiting = {
            let mut all = self.waiting.lock();
            if all.len() >= self.most_waiting || !all.insert(who) {
                return None;
            }
            Waiting {
                all: Arc::clone(&self.waiting),
                who,
            }
        };
        let (answer, answered) = sync_channel(1);
        let started = crate::counted::thread_under(
            "ardia-window-preview",
            crate::counted::token(),
            move || {
                let found = work();
                drop(waiting);
                let _ = answer.send(found);
            },
        );
        if let Err(problem) = started {
            log::warn!("a window preview wasn't taken: {problem}");
            return None;
        }
        answered.recv_timeout(self.limit).ok().flatten()
    }
}

#[cfg(test)]
mod tests {
    use std::sync::mpsc::{Receiver, Sender, channel};

    use super::*;

    const SOON: Duration = Duration::from_millis(50);
    const PLENTY: Duration = Duration::from_secs(30);

    fn hangs_until_told() -> (Sender<()>, impl FnOnce() -> Option<u32> + Send + 'static) {
        let (tell, told): (Sender<()>, Receiver<()>) = channel();
        (tell, move || {
            let _ = told.recv();
            Some(1)
        })
    }

    fn settled(patience: &Patience<u32>, count: usize) {
        while patience.waiting.lock().len() != count {
            std::thread::yield_now();
        }
    }

    #[test]
    fn a_window_that_hangs_holds_up_no_other_and_is_asked_again_once_it_answers() {
        let patience = Patience::new(4, SOON);
        let (tell, hung) = hangs_until_told();
        assert_eq!(patience.ask(1, hung), None);
        assert_eq!(
            patience.ask(1, || -> Option<u32> { panic!("asked twice") }),
            None
        );
        let patient = Patience {
            limit: PLENTY,
            waiting: Arc::clone(&patience.waiting),
            most_waiting: 4,
        };
        assert_eq!(patient.ask(2, || Some(2)), Some(2));
        settled(&patience, 1);
        drop(tell);
        settled(&patience, 0);
        assert_eq!(patient.ask(1, || Some(3)), Some(3));
    }

    #[test]
    fn only_so_many_windows_can_hang_at_once() {
        let patience = Patience::new(2, SOON);
        let (first, hung) = hangs_until_told();
        assert_eq!(patience.ask(1, hung), None);
        let (second, hung) = hangs_until_told();
        assert_eq!(patience.ask(2, hung), None);
        assert_eq!(
            patience.ask(3, || -> Option<u32> { panic!("one too many") }),
            None
        );
        drop((first, second));
        settled(&patience, 0);
    }

    #[test]
    fn a_window_whose_preview_panics_is_let_go() {
        let patience = Patience::new(1, PLENTY);
        assert_eq!(
            patience.ask(1, || -> Option<u32> { panic!("no picture") }),
            None
        );
        settled(&patience, 0);
    }
}
