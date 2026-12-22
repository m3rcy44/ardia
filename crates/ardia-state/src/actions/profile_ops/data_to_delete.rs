use super::*;
use crate::profiles::ProfileDataToDelete;
use crate::store::BrowserStore;

impl BrowserState {
    pub fn data_to_delete_with(&self, id: &ProfileId) -> Option<ProfileDataToDelete> {
        let profile = self.profiles.get(id)?;
        let data = self.engine_profile(id);
        let mut others = self.profiles.keys().filter(|other| *other != id);
        Some(ProfileDataToDelete {
            profile: id.clone(),
            name: profile.name.clone(),
            containers: profile.containers.iter().map(|c| c.id.clone()).collect(),
            whole_folder: !others.any(|other| self.engine_profile(other) == data),
            data,
            chromium_done: false,
            extra: Default::default(),
        })
    }

    pub(crate) fn note_deletion(&mut self, mut new: ProfileDataToDelete) {
        let notes = &mut Arc::make_mut(&mut self.persisted).data_to_delete;
        if let Some(at) = notes.iter().position(|old| old.is_same_deletion(&new)) {
            let mut old = notes.remove(at);
            old.containers.retain(|id| !new.containers.contains(id));
            new.containers.append(&mut old.containers);
            new.extra = old.extra;
        }
        if new.whole_folder || !new.containers.is_empty() || !new.extra.is_empty() {
            notes.push(new);
        }
    }
}

impl Tx<'_> {
    pub(super) fn note_data_to_delete(&mut self, id: &ProfileId) {
        if let Some(new) = self.s.data_to_delete_with(id) {
            self.s.note_deletion(new);
        }
    }

    fn data_deleted(&mut self, finished: &ProfileDataToDelete) {
        let mut notes = self.s.persisted.data_to_delete.iter();
        if notes.any(|left| left.is_same_deletion(finished)) {
            let persisted = Arc::make_mut(&mut self.s.persisted);
            persisted.data_to_delete.retain_mut(|left| {
                if !left.is_same_deletion(finished) {
                    return true;
                }
                left.containers
                    .retain(|id| !finished.containers.contains(id));
                left.chromium_done = left.containers.is_empty();
                !left.chromium_done || !left.extra.is_empty()
            });
            self.out.changes.note(Topics::PROFILES, false);
        }
    }
}

impl BrowserStore {
    pub fn profile_data_deleted(&self, finished: &ProfileDataToDelete) -> Result<(), ActionError> {
        self.dispatch_batch_with(|tx| {
            tx.data_deleted(finished);
            Ok(())
        })
        .map(drop)
    }
}

#[cfg(test)]
mod tests {
    use crate::ids::IdGen;
    use crate::persistence::session::{LoadOptions, session_from_doc};
    use crate::{BrowserState, BrowserStore, ContainerId, ProfileId, actions::Action};
    use serde_json::{Value, json};

    fn reloaded(store: &BrowserStore) -> BrowserState {
        let state = store.snapshot();
        let saved: Value = serde_json::from_str(&state.session_json()).unwrap();
        assert_eq!(saved, state.to_session_value());
        let Value::Object(saved) = saved else {
            panic!("a session is an object");
        };
        let (data, dropped) = session_from_doc(saved, LoadOptions::default());
        assert_eq!(dropped, 0);
        BrowserState::from_session(data, 0)
    }

    #[test]
    fn a_deleted_profile_is_noted_with_its_containers_until_its_data_is_gone() {
        let store = BrowserStore::in_memory(BrowserState::default(), IdGen::new(1));
        let [work, side, bank] = ["work", "side", "bank"].map(ProfileId::new);
        for id in [&ProfileId::default_profile(), &work, &side, &bank] {
            let _ = store.dispatch(Action::CreateProfileAs {
                id: id.clone(),
                name: id.to_string(),
                color: None,
                icon: None,
            });
        }
        let share = |profile: &ProfileId| {
            store
                .dispatch(Action::ShareProfileData {
                    profile: profile.clone(),
                    with: work.clone(),
                })
                .unwrap();
        };
        let delete = |profile: &ProfileId| {
            store
                .dispatch(Action::DeleteProfile {
                    profile: profile.clone(),
                })
                .unwrap();
        };
        let containers = |profile: &ProfileId| -> Vec<ContainerId> {
            let state = store.snapshot();
            let own = state.profiles[profile].containers.iter();
            own.map(|container| container.id.clone()).collect()
        };
        for container in containers(&side) {
            store
                .dispatch(Action::DeleteContainer {
                    profile: side.clone(),
                    container,
                })
                .unwrap();
        }
        share(&side);
        delete(&side);
        assert!(reloaded(&store).persisted.data_to_delete.is_empty());

        let (of_bank, of_work) = (containers(&bank), containers(&work));
        assert!(!of_bank.is_empty() && !of_work.is_empty());
        share(&bank);
        delete(&bank);
        delete(&work);
        let notes = reloaded(&store).persisted.data_to_delete.clone();
        assert_eq!(notes, store.snapshot().persisted.data_to_delete);
        let noted: Vec<_> = notes
            .iter()
            .map(|left| (&left.profile, left.data.as_str(), left.containers.clone()))
            .collect();
        assert_eq!(noted, [(&bank, "work", of_bank), (&work, "work", of_work)]);

        store.profile_data_deleted(&notes[0]).unwrap();
        store.profile_data_deleted(&notes[0]).unwrap();
        assert_eq!(reloaded(&store).persisted.data_to_delete, notes[1..]);
    }

    #[test]
    fn a_part_only_a_newer_build_knows_stays_in_the_note_when_this_builds_part_is_done() {
        let store = BrowserStore::in_memory(BrowserState::default(), IdGen::new(1));
        let state = store.snapshot();
        let mut saved = state.to_session_value();
        saved["profileDataToDelete"] = json!([
            { "profile": "known", "data": "known", "name": "Known", "containers": ["known-work"] },
            {
                "profile": "newer", "data": "newer", "name": "Newer", "containers": ["newer-work"],
                "webkit": { "trying": "9.9 on 99" }
            }
        ]);
        let Value::Object(doc) = saved.clone() else {
            panic!("a session is an object");
        };
        let (data, dropped) = session_from_doc(doc, LoadOptions::default());
        assert_eq!(dropped, 0);
        let store = BrowserStore::in_memory(BrowserState::from_session(data, 0), IdGen::new(1));
        let notes = || reloaded(&store).to_session_value()["profileDataToDelete"].clone();
        assert_eq!(notes(), saved["profileDataToDelete"]);

        for note in &store.snapshot().persisted.data_to_delete {
            store.profile_data_deleted(note).unwrap();
        }
        let mut left = saved["profileDataToDelete"][1].clone();
        left["containers"] = json!([]);
        left["chromiumDone"] = json!(true);
        assert_eq!(notes(), json!([left]));
    }

    fn with_notes(notes: Value) -> BrowserStore {
        let mut saved = BrowserState::default().to_session_value();
        saved["profileDataToDelete"] = notes;
        let Value::Object(saved) = saved else {
            panic!("a session is an object");
        };
        let (data, _) = session_from_doc(saved, LoadOptions::default());
        let store = BrowserStore::in_memory(BrowserState::from_session(data, 0), IdGen::new(1));
        for id in ["work", "side"] {
            store
                .dispatch(Action::CreateProfileAs {
                    id: ProfileId::new(id),
                    name: id.into(),
                    color: None,
                    icon: None,
                })
                .unwrap();
        }
        store
    }

    fn noted(store: &BrowserStore) -> Value {
        let saved = reloaded(store).to_session_value();
        saved
            .get("profileDataToDelete")
            .cloned()
            .unwrap_or_default()
    }

    #[test]
    fn deleting_a_profile_again_keeps_what_an_earlier_note_still_has_to_do() {
        let own = [
            "side-personal",
            "side-work",
            "side-banking",
            "side-shopping",
        ];
        for shared in [false, true] {
            for with_containers in [false, true] {
                let data = if shared { "work" } else { "side" };
                let old = |data: &str| {
                    json!({
                        "profile": "side", "data": data, "name": "Old",
                        "containers": ["old-one", "side-work"], "webkit": "waiting"
                    })
                };
                for (earlier, same_folder) in [(data, true), ("elsewhere", false)] {
                    let case = format!("{shared} {with_containers} {earlier}");
                    let store = with_notes(json!([old(earlier)]));
                    let side = ProfileId::new("side");
                    if shared {
                        store
                            .dispatch(Action::ShareProfileData {
                                profile: side.clone(),
                                with: ProfileId::new("work"),
                            })
                            .unwrap();
                    }
                    for container in own.iter().filter(|_| !with_containers) {
                        store
                            .dispatch(Action::DeleteContainer {
                                profile: side.clone(),
                                container: ContainerId::new(container),
                            })
                            .unwrap();
                    }
                    store
                        .dispatch(Action::DeleteProfile { profile: side })
                        .unwrap();

                    let containers = if with_containers { &own[..] } else { &[] };
                    let mut new = json!({
                        "profile": "side", "data": data, "name": "side", "containers": containers
                    });
                    if !shared {
                        new["wholeFolder"] = json!(true);
                    }
                    let needed = !shared || with_containers;
                    let expected = if same_folder {
                        let left = new["containers"].as_array_mut().unwrap();
                        left.push(json!("old-one"));
                        if !with_containers {
                            left.push(json!("side-work"));
                        }
                        new["webkit"] = json!("waiting");
                        json!([new])
                    } else if !needed {
                        json!([old(earlier)])
                    } else {
                        json!([old(earlier), new])
                    };
                    assert_eq!(noted(&store), expected, "{case}");
                }
            }
        }
    }

    #[test]
    fn the_caller_decides_what_a_deletion_notes() {
        let side = ProfileId::new("side");
        for (whole, with_containers) in [(true, true), (false, true), (false, false)] {
            let store = with_notes(json!([]));
            let mut note = store.snapshot().data_to_delete_with(&side).unwrap();
            assert!(note.whole_folder && !note.containers.is_empty());
            note.whole_folder = whole;
            if !with_containers {
                note.containers.clear();
            }
            store.delete_profile_noting(note.clone()).unwrap();
            assert!(!store.snapshot().profiles.contains_key(&side));
            let expected = if with_containers { vec![note] } else { vec![] };
            assert_eq!(reloaded(&store).persisted.data_to_delete, expected);
        }
    }

    #[test]
    fn a_later_deletion_that_keeps_the_data_takes_back_an_earlier_whole_deletion() {
        let old = |containers: Value| {
            json!({
                "profile": "side", "data": "work", "name": "Old",
                "containers": containers, "wholeFolder": true
            })
        };
        for (left, expected) in [
            (
                json!(["old"]),
                json!([{ "profile": "side", "data": "work", "name": "side", "containers": ["old"] }]),
            ),
            (json!([]), Value::Null),
        ] {
            let store = with_notes(json!([old(left)]));
            let side = ProfileId::new("side");
            for container in store.snapshot().profiles[&side].containers.clone() {
                store
                    .dispatch(Action::DeleteContainer {
                        profile: side.clone(),
                        container: container.id,
                    })
                    .unwrap();
            }
            store
                .dispatch(Action::ShareProfileData {
                    profile: side.clone(),
                    with: ProfileId::new("work"),
                })
                .unwrap();
            store
                .dispatch(Action::DeleteProfile { profile: side })
                .unwrap();
            assert_eq!(noted(&store), expected);
        }
    }

    #[test]
    fn a_finished_deletion_leaves_other_folders_and_containers_noted() {
        let note = |data: &str, containers: Value| json!({ "profile": "gone", "data": data, "name": "Gone", "containers": containers });
        let store = with_notes(json!([
            note("one", json!(["a", "b"])),
            note("two", json!(["a"]))
        ]));
        let mut finished = store.snapshot().persisted.data_to_delete[0].clone();
        finished.containers.pop();
        store.profile_data_deleted(&finished).unwrap();
        assert_eq!(
            noted(&store),
            json!([note("one", json!(["b"])), note("two", json!(["a"]))])
        );
    }

    #[test]
    fn a_note_is_loaded_for_every_profile_that_can_be_saved_and_for_no_private_one() {
        let note = |profile: &str, data: &str| json!({ "profile": profile, "data": data, "name": "", "containers": ["bank"] });
        let store = with_notes(json!([
            note("work@example", ""),
            note("mail@home", "mail@home"),
            note("incognito:w-1@work", "work"),
            note("private", "incognito:w-1@work"),
            note("constructor", "work"),
        ]));
        let kept = json!([note("work@example", ""), note("mail@home", "mail@home")]);
        assert_eq!(noted(&store), kept);

        let store = with_notes(json!([]));
        let id = ProfileId::new("work@example");
        store
            .dispatch(Action::CreateProfileAs {
                id: id.clone(),
                name: "Work".into(),
                color: None,
                icon: None,
            })
            .unwrap();
        store
            .dispatch(Action::ShareProfileData {
                profile: id.clone(),
                with: ProfileId::new("work"),
            })
            .unwrap();
        assert!(reloaded(&store).profiles.contains_key(&id));
        store
            .dispatch(Action::DeleteProfile {
                profile: id.clone(),
            })
            .unwrap();
        let notes = reloaded(&store).persisted.data_to_delete.clone();
        assert_eq!((notes.len(), &notes[0].profile), (1, &id));
        assert!(!notes[0].containers.is_empty());
    }
}
