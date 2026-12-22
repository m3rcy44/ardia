use super::*;
use crate::profiles::ProfileDataToDelete;

impl BrowserStore {
    pub fn delete_profile_noting(&self, note: ProfileDataToDelete) -> Result<Outcome, ActionError> {
        let now = (self.clock)();
        let profile = note.profile.clone();
        let delete = |state: &BrowserState, ids: &IdGen| {
            let (mut next, done) = state.reduce(Action::DeleteProfile { profile }, now, ids)?;
            let before = state.persisted.data_to_delete.clone();
            Arc::make_mut(&mut next.persisted).data_to_delete = before;
            next.note_deletion(note);
            Ok((next, done))
        };
        self.commit_if(|_| true, delete)
            .map(Option::unwrap_or_default)
    }
}
