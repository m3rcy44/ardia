use std::path::PathBuf;

use ardia_engine::{EngineError, EngineProfileId};
use ardia_state::actions::{Action, ActionError, Outcome};
use ardia_state::platform::Platform;
use ardia_state::profiles::ProfileDataToDelete;
use ardia_state::windows::ToastKind;
use ardia_state::{BrowserState, ProfileId};
use ardia_ui::settings::DeletedData;
use futures::channel::mpsc;
use futures::channel::oneshot::Receiver;
use futures::future::{LocalBoxFuture, join_all};
use futures::{FutureExt as _, StreamExt as _};

use super::folders::{data_folder, same_folder_in};
use super::same_folder;
use crate::coordinator::{AppCoordinator, ContainerData};
use crate::reconcile::{canonical_profile_folder, chromium_profile_folder};

pub(crate) const DELETE_PROFILE_DATA: &str = "ac_profile_data_delete";

pub(crate) struct DeletedProfile {
    pub note: ProfileDataToDelete,
    pub engine: Option<EngineProfileId>,
    pub containers: Vec<ContainerData>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
enum DataLeft {
    Nothing,
    UntilRestart,
    Unanswered,
    Refused,
}

type Removal = LocalBoxFuture<'static, DataLeft>;

impl DataLeft {
    fn after(problem: &EngineError) -> Self {
        log::warn!("the engine kept a deleted profile's data: {problem}");
        match problem {
            EngineError::NotLoaded(_) | EngineError::NotStarted | EngineError::Cancelled => {
                Self::Unanswered
            }
            _ => Self::Refused,
        }
    }

    fn message(self, name: &str) -> Option<(ToastKind, String)> {
        match self {
            Self::Nothing => None,
            Self::UntilRestart | Self::Unanswered => Some((
                ToastKind::Info,
                format!("Some data of “{name}” will be deleted when you restart Ardia"),
            )),
            Self::Refused => Some((
                ToastKind::Error,
                format!("Ardia couldn't delete the data of “{name}”. It's still on this computer"),
            )),
        }
    }
}

pub(crate) struct ProfileFolder {
    pub name: String,
    pub current_engine: Option<EngineProfileId>,
    pub shared: bool,
    pub deletes: DeletedData,
}

struct FolderUse {
    name: String,
    data: Option<PathBuf>,
    current_engine: Option<EngineProfileId>,
    orphaned: Vec<(String, EngineProfileId)>,
    others: Vec<(String, Option<EngineProfileId>)>,
    has_containers: bool,
    said_to_stay: bool,
}

impl FolderUse {
    fn compare_on_disk(self) -> ProfileFolder {
        let same = |a: &str, b: &str| same_folder_in(self.data.as_deref(), a, b);
        let owner = match self.current_engine {
            Some(id) => Some((self.name.clone(), id)),
            None => self
                .orphaned
                .iter()
                .find(|(folder, _)| same(folder, &self.name))
                .cloned(),
        };
        let shared = self.others.iter().any(|(folder, engine)| {
            same(folder, &self.name)
                || owner
                    .as_ref()
                    .is_some_and(|(owned, id)| *engine == Some(*id) || same(folder, owned))
        });
        ProfileFolder {
            deletes: DeletedData::decide(
                Platform::current(),
                self.name == "Default",
                shared || self.said_to_stay,
                self.has_containers,
            ),
            current_engine: owner.map(|(_, id)| id),
            name: self.name,
            shared,
        }
    }
}

impl AppCoordinator {
    fn folder_use<'a>(
        &self,
        state: &BrowserState,
        name: String,
        current_engine: Option<EngineProfileId>,
        has_containers: bool,
        others: impl Iterator<Item = &'a ProfileId>,
    ) -> FolderUse {
        FolderUse {
            name,
            has_containers,
            said_to_stay: false,
            data: self
                .engine()
                .and_then(|engine| data_folder(engine.as_ref())),
            current_engine,
            others: others
                .map(|other| {
                    let folder = canonical_profile_folder(state, other);
                    (folder, self.engine_profile(other))
                })
                .collect(),
            orphaned: self
                .bridge
                .lock()
                .lifecycle
                .profiles
                .orphaned
                .iter()
                .map(|(folder, id)| (folder.clone(), *id))
                .collect(),
        }
    }

    fn listed_folder_use(&self, state: &BrowserState, profile: &ProfileId) -> FolderUse {
        self.folder_use(
            state,
            canonical_profile_folder(state, profile),
            self.engine_profile(profile),
            state
                .profiles
                .get(profile)
                .is_some_and(|profile| !profile.containers.is_empty()),
            state.profiles.keys().filter(|other| *other != profile),
        )
    }

    pub(crate) fn note_for_deleting(
        &self,
        state: &BrowserState,
        profile: &ProfileId,
    ) -> Option<ProfileDataToDelete> {
        let mut note = state.data_to_delete_with(profile)?;
        let folder = self.listed_folder_use(state, profile).compare_on_disk();
        note.whole_folder = folder.deletes == DeletedData::Everything;
        if folder.deletes == DeletedData::Nothing {
            note.containers.clear();
        }
        Some(note)
    }

    pub(crate) fn commit_action(&self, action: Action) -> Result<Outcome, ActionError> {
        let store = self.store();
        if let Action::DeleteProfile { profile } = &action
            && let Some(note) = self.note_for_deleting(&store.snapshot(), profile)
        {
            return store.delete_profile_noting(note);
        }
        store.dispatch(action)
    }

    #[cfg(test)]
    pub(crate) fn profile_folder(
        &self,
        state: &BrowserState,
        profile: &ProfileId,
    ) -> ProfileFolder {
        self.listed_folder_use(state, profile).compare_on_disk()
    }

    pub(crate) fn data_deleted_with(&self, profile: &ProfileId) -> Receiver<DeletedData> {
        let folder = self.listed_folder_use(&self.store().snapshot(), profile);
        let (answer, reply) = futures::channel::oneshot::channel();
        let started = crate::counted::thread_under(
            "ardia-profile-folder",
            crate::counted::token(),
            move || {
                let _ = answer.send(folder.compare_on_disk().deletes);
            },
        );
        if let Err(problem) = started {
            log::warn!("couldn't check a profile's folder: {problem}");
        }
        reply
    }

    pub(crate) fn finish_profile_deletions(&self) {
        let state = self.store().snapshot();
        let notes = state.persisted.data_to_delete.iter();
        for note in notes.filter(|note| !note.chromium_done) {
            let folder = chromium_profile_folder(&note.data);
            let containers = note.containers.iter().map(|container| ContainerData {
                folder: folder.clone(),
                engine_profile: None,
                container: container.clone(),
                tabs: Vec::new(),
            });
            self.delete_saved_profile(DeletedProfile {
                containers: containers.collect(),
                engine: None,
                note: note.clone(),
            });
        }
    }

    pub(crate) fn delete_profile_once_saved(&self, deleted: DeletedProfile) {
        let (tell, mut saves) = mpsc::unbounded();
        self.store().when_session_saved(move |saved| {
            let _ = tell.unbounded_send(saved);
        });
        let first = saves.next().now_or_never().flatten();
        if first == Some(true) {
            return self.delete_saved_profile(deleted);
        }
        let me = self.weak();
        self.spawn(async move {
            let mut saves = futures::stream::iter(first).chain(saves);
            let mut told = false;
            while let Some(saved) = saves.next().await {
                let Some(me) = me.upgrade() else {
                    return;
                };
                if saved {
                    return me.delete_saved_profile(deleted);
                }
                if !std::mem::replace(&mut told, true) {
                    let name = &deleted.note.name;
                    me.notify(
                        ToastKind::Error,
                        format!(
                            "Ardia couldn't save that “{name}” was deleted. It keeps trying, and “{name}” comes back if you quit before that works"
                        ),
                    );
                }
            }
        });
    }

    fn delete_saved_profile(&self, deleted: DeletedProfile) {
        let DeletedProfile {
            note,
            engine,
            containers,
        } = deleted;
        let state = self.store().snapshot();
        let mut folder = self.folder_use(
            &state,
            chromium_profile_folder(&note.data),
            engine,
            !note.containers.is_empty(),
            state.profiles.keys(),
        );
        folder.said_to_stay = !note.whole_folder;
        let folder = folder.compare_on_disk();
        let whole = folder.deletes == DeletedData::Everything;
        let mut removals = Vec::new();
        match folder.current_engine {
            engine if whole => removals.push(self.remove_folder(engine, &folder.name)),
            Some(engine) if folder.shared => self.leave_to_idle_sweep(folder.name, engine),
            Some(engine) => {
                self.close_blocker_for_profile(engine);
                self.release_hidden_of_profile(engine);
                self.leave_to_idle_sweep(folder.name, engine);
            }
            None => {}
        }
        if folder.deletes == DeletedData::OnlyContainers {
            let kept = |container: &ContainerData| {
                let mut profiles = state.profiles.values();
                profiles.any(|profile| profile.container(&container.container).is_some())
            };
            let own = containers.into_iter().filter(|container| !kept(container));
            removals.extend(own.map(|container| self.remove_container(container)));
        }
        let me = self.weak();
        let consent = crate::counted::token();
        self.spawn(async move {
            let left = join_all(removals).await;
            let worst = left.iter().copied().max().unwrap_or(DataLeft::Nothing);
            if whole {
                let count = if worst == DataLeft::Nothing {
                    "profile_data_removed"
                } else {
                    "profile_data_left"
                };
                ardia_telemetry::counts::add_for(consent.as_ref(), count, 1);
            }
            let Some(me) = me.upgrade() else {
                return;
            };
            if let Some((kind, message)) = worst.message(&note.name) {
                me.notify(kind, message);
            }
            if !left.contains(&DataLeft::Unanswered)
                && let Err(problem) = me.store().profile_data_deleted(&note)
            {
                log::warn!("a finished profile deletion is asked for again at launch: {problem}");
            }
        });
    }

    fn remove_container(&self, mut container: ContainerData) -> Removal {
        container.engine_profile = container.engine_profile.filter(|id| {
            self.engine()
                .is_some_and(|engine| engine.profile_info(*id).is_ok())
        });
        let deleted = self.delete_container_data(container);
        async move {
            match deleted.await.unwrap_or(Err(EngineError::Cancelled)) {
                Ok(()) | Err(EngineError::Unsupported(_)) => DataLeft::Nothing,
                Err(problem) => DataLeft::after(&problem),
            }
        }
        .boxed_local()
    }

    fn remove_folder(&self, engine_profile: Option<EngineProfileId>, folder: &str) -> Removal {
        if let Some(profile) = engine_profile {
            self.bridge
                .lock()
                .lifecycle
                .profiles
                .orphaned
                .retain(|_, current| *current != profile);
            self.close_blocker_for_profile(profile);
        }
        let Some(engine) = self.engine() else {
            return futures::future::ready(DataLeft::Unanswered).boxed_local();
        };
        let recorded = engine_profile
            .and_then(|profile| engine.profile_info(profile).ok())
            .and_then(|info| {
                let name = std::path::Path::new(&info.path).file_name()?.to_str()?;
                same_folder(name, folder, Some(engine.as_ref())).then(|| name.to_owned())
            });
        let folder = recorded.as_deref().unwrap_or(folder);
        let args = serde_json::json!({ "folder": folder }).to_string();
        let reply = engine.call_service(DELETE_PROFILE_DATA, "", &args);
        if let Some(profile) = engine_profile {
            self.release_hidden_of_profile(profile);
        }
        async move {
            match reply.await {
                Ok(answer) if answer["deleted"] == true => DataLeft::Nothing,
                Ok(_) => DataLeft::UntilRestart,
                Err(problem) => DataLeft::after(&problem),
            }
        }
        .boxed_local()
    }
}

#[cfg(test)]
mod tests;
