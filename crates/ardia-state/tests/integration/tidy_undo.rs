use crate::common::{World, check_invariants};
use ardia_state::TabId;
use ardia_state::actions::Action;
use ardia_state::model::TabPin;
use ardia_state::tidy::{TidyScope, tidied_in, tidy_plan_in};

#[test]
fn undoing_tidy_pins_takes_a_pin_out_of_every_folder_around_it() {
    let mut w = World::new();
    let window = w.open();
    let urls = [
        "https://x.com/1",
        "https://github.com/a",
        "https://github.com/b",
        "https://github.com/c",
    ];
    let ids: Vec<TabId> = urls.iter().map(|url| w.open_tab(&window, url)).collect();
    for id in &ids {
        w.set_pin(id, Some(TabPin::Row));
    }
    for (tabs, name) in [(&ids[..3], "Work"), (&ids[1..3], "Code")] {
        w.act(Action::CreateGroup {
            tabs: tabs.to_vec(),
            name: name.into(),
        });
    }
    let before = w.state.clone();
    let folders = |state: &ardia_state::BrowserState| -> Vec<(String, Vec<TabId>)> {
        state
            .groups
            .values()
            .map(|g| (g.name.clone(), g.tab_ids.clone()))
            .collect()
    };
    let plan = tidy_plan_in(&w.state, window.as_str(), None, TidyScope::Pins).expect("a plan");
    let tidied = tidied_in(&w.state, window.as_str(), &plan, TidyScope::Pins).expect("a record");
    w.act(Action::TidyPins {
        window: window.clone(),
    });
    check_invariants(&w.state);
    let filed = w.state.group_of(ids[3].as_str()).expect("filed");
    assert_eq!(filed.name, "Code");

    w.act(Action::UntidyTabs { tidied });
    check_invariants(&w.state);
    assert!(w.state.group_of(ids[3].as_str()).is_none());
    assert_eq!(w.state.tabs[&ids[3]].pin, Some(TabPin::Row));
    assert_eq!(folders(&w.state), folders(&before));
    assert_eq!(
        w.state.windows[&window].tab_ids,
        before.windows[&window].tab_ids
    );
}
