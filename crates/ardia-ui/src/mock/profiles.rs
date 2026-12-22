use ardia_state::ProfileId;
use ardia_state::platform::Platform;
use futures::channel::oneshot;

use super::MockUiHost;
use crate::settings::{DeletedData, DeletedReply};

impl MockUiHost {
    pub(super) fn deleted_by_key(&self, profile: &ProfileId) -> DeletedReply {
        let state = self.store.snapshot();
        let key = state.engine_profile(profile);
        let shared = state
            .profiles
            .keys()
            .any(|other| other != profile && state.engine_profile(other) == key);
        let has_containers = state
            .profiles
            .get(profile)
            .is_some_and(|profile| !profile.containers.is_empty());
        let (answer, reply) = oneshot::channel();
        let _ = answer.send(DeletedData::decide(
            Platform::current(),
            key.is_empty(),
            shared,
            has_containers,
        ));
        reply
    }
}
