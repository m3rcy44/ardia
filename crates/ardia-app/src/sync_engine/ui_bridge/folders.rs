use std::sync::Arc;

use crate::coordinator::AppCoordinator;
use crate::shared_folders::SharedFolders;

pub(crate) fn start_shared_folders(coordinator: &AppCoordinator, shared: Arc<SharedFolders>) {
    coordinator.bridge.lock().shared_folders = Some(shared.clone());
    shared.start();
    watch_store_for_folders(coordinator, &shared);
}

fn watch_store_for_folders(coordinator: &AppCoordinator, shared: &Arc<SharedFolders>) {
    use ardia_state::actions::Topics;
    let shared = Arc::downgrade(shared);
    let topics = Topics::TABS | Topics::GROUPS | Topics::WINDOWS | Topics::FOCUS;
    let subscription =
        coordinator
            .store
            .subscribe(ardia_state::Interest::Topics(topics), move |_| {
                if let Some(shared) = shared.upgrade() {
                    shared.note_store_change();
                }
            });
    std::mem::forget(subscription);
}
