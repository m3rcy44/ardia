use std::sync::Arc;
use std::time::Instant;

use super::{ConfigTheme, ThemeName};
use crate::folder_watch::FolderWatcher;

#[derive(Default)]
pub(super) enum Watch {
    #[default]
    Idle,
    Live(Arc<FolderWatcher>),
    Stopped,
}

pub(super) type UsedWatcher = Option<Arc<FolderWatcher>>;

#[cfg(test)]
pub(super) type Meanwhile = Box<dyn FnOnce(&Arc<FolderWatcher>) + Send>;

impl ConfigTheme {
    pub(super) fn follow_links(&self, name: &ThemeName, used: &mut UsedWatcher) {
        let paths = self.watch_paths(name);
        let mut watched = self.watched.lock();
        if *watched == paths {
            return;
        }
        *used = self.live_watcher();
        if let Some(watcher) = used {
            watcher.watch(paths.clone());
            *watched = paths;
            #[cfg(test)]
            self.run_meanwhile(watcher);
        }
    }

    pub fn watch(self: &Arc<Self>) {
        if let Some(unused) = self.install_watcher() {
            unused.stop_by(Instant::now());
        }
    }

    fn install_watcher(self: &Arc<Self>) -> Option<Arc<FolderWatcher>> {
        let _one_at_a_time = self.reconciling.lock();
        if self.stopped() {
            return None;
        }
        let me = Arc::downgrade(self);
        let watcher = Arc::new(FolderWatcher::new(Box::new(move |_| {
            if let Some(me) = me.upgrade() {
                me.reconcile();
                if !me.stopped() {
                    me.tell_folder_changed();
                }
            }
        })));
        let paths = self.watch_paths(&self.shown_name().unwrap_or(ThemeName::Own));
        watcher.watch(paths.clone());
        *self.watched.lock() = paths;
        #[cfg(test)]
        self.run_meanwhile(&watcher);
        let mut watch = self.watch.lock();
        if matches!(*watch, Watch::Stopped) {
            return Some(watcher);
        }
        match std::mem::replace(&mut *watch, Watch::Live(watcher)) {
            Watch::Live(replaced) => Some(replaced),
            Watch::Idle | Watch::Stopped => None,
        }
    }

    pub(super) fn stopped(&self) -> bool {
        matches!(*self.watch.lock(), Watch::Stopped)
    }

    pub(super) fn live_watcher(&self) -> Option<Arc<FolderWatcher>> {
        match &*self.watch.lock() {
            Watch::Live(watcher) => Some(Arc::clone(watcher)),
            Watch::Idle | Watch::Stopped => None,
        }
    }

    pub fn stop(&self) {
        let watch = std::mem::replace(&mut *self.watch.lock(), Watch::Stopped);
        if let Watch::Live(watcher) = watch {
            watcher.stop_by(Instant::now());
        }
    }
}

#[cfg(test)]
impl ConfigTheme {
    fn run_meanwhile(&self, watcher: &Arc<FolderWatcher>) {
        let meanwhile = self.meanwhile.lock().take();
        if let Some(meanwhile) = meanwhile {
            meanwhile(watcher);
        }
    }

    pub(crate) fn once_a_watcher_is_used(
        &self,
        run: impl FnOnce(&Arc<FolderWatcher>) + Send + 'static,
    ) {
        *self.meanwhile.lock() = Some(Box::new(run));
    }

    pub(crate) fn watches(&self) -> bool {
        self.live_watcher().is_some()
    }
}
