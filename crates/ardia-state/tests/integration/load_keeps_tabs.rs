use crate::common::{T0, check_invariants, reloaded};
use ardia_state::persistence::session::{LoadOptions, session_from_doc};
use ardia_state::{BrowserState, TabId};
use serde_json::{Value, json};

const TABS: [&str; 3] = ["one", "two", "three"];
const HOMES: [&str; 3] = ["a", "b", "gone"];

fn tab(id: &str, window: &str, pin: Value) -> Value {
    json!({
        "id": id,
        "windowId": window,
        "profileId": "default",
        "url": format!("https://{id}.example/"),
        "pin": pin,
    })
}

fn window(id: &str, tabs: &[&str]) -> Value {
    json!({"id": id, "profileId": "default", "tabIds": tabs, "activeTabIds": {}})
}

fn load(doc: Value) -> (BrowserState, usize) {
    let Value::Object(doc) = doc else {
        panic!("a session is an object");
    };
    let (data, dropped) = session_from_doc(doc, LoadOptions::default());
    let (state, repaired) = BrowserState::hydrate(data, T0);
    (state, dropped + repaired)
}

#[test]
fn every_saved_tab_loads_however_its_windows_list_it() {
    let places = HOMES.len() * 4;
    for pin in [Value::Null, json!({"as": "row"}), json!({"as": "tile"})] {
        for damaged in [false, true] {
            for case in 0..places.pow(TABS.len() as u32) {
                let place = |n: usize| case / places.pow(n as u32) % places;
                let home = |n: usize| HOMES[place(n) % HOMES.len()];
                let listed = |bit: usize| -> Vec<&str> {
                    (0..TABS.len())
                        .filter(|n| ((place(*n) / HOMES.len()) >> bit) & 1 == 1)
                        .map(|n| TABS[n])
                        .collect()
                };
                let mut second = window("b", &listed(1));
                if damaged {
                    second["tabIds"] = json!("lost");
                }
                let (state, _) = load(json!({
                    "version": 12,
                    "windows": [window("a", &listed(0)), second],
                    "tabs": [
                        tab(TABS[0], home(0), pin.clone()),
                        tab(TABS[1], home(1), Value::Null),
                        tab(TABS[2], home(2), Value::Null),
                    ],
                }));
                check_invariants(&state);
                for (n, id) in TABS.iter().enumerate() {
                    let kept = state.tab(id).map(|t| t.window_id.as_str());
                    assert_eq!(kept, Some(home(n)), "{id}, case {case}, damaged {damaged}");
                }
                let pinned = state.tab(TABS[0]).is_some_and(|t| t.is_pinned());
                assert_eq!(pinned, !pin.is_null(), "case {case}, damaged {damaged}");
                let again = reloaded(&state, T0 + 1);
                assert!(TABS.iter().all(|id| again.tab(id).is_some()), "case {case}");
            }
        }
    }
}

#[test]
fn a_lost_window_comes_back_with_its_folder_and_keeps_the_original_file() {
    let (state, repaired) = load(json!({
        "version": 12,
        "windows": [window("a", &["one"]), {"id": "gone"}],
        "tabs": [
            tab("one", "a", Value::Null),
            tab("two", "gone", Value::Null),
            tab("three", "gone", Value::Null),
        ],
        "groups": [{
            "id": "g", "windowId": "gone", "profileId": "default",
            "name": "Reading", "tabIds": ["two", "three"],
        }],
    }));
    check_invariants(&state);
    assert_eq!(
        state.windows["gone"].tab_ids,
        ["two", "three"].map(TabId::new)
    );
    assert_eq!(state.groups["g"].name, "Reading");
    assert_eq!(state.groups["g"].tab_ids.len(), 2);
    assert!(repaired > 0, "a repair keeps the original file aside");
}

#[test]
fn a_blank_tab_nobody_lists_stays_gone() {
    for url in ["", "about:blank"] {
        let mut blank = tab("two", "gone", Value::Null);
        blank["url"] = json!(url);
        let (state, _) = load(json!({
            "version": 12,
            "windows": [window("a", &["one"])],
            "tabs": [tab("one", "a", Value::Null), blank],
        }));
        assert_eq!(state.windows.len(), 1, "{url:?}");
        assert!(state.tab("two").is_none(), "{url:?}");
    }
}
