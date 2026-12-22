use crate::common::{World, check_invariants};
use ardia_state::actions::Action;
use ardia_state::model::TabPin;
use ardia_state::{TabId, WindowId};

const A: &str = "https://a.test/";
const B: &str = "https://b.test/";
const C: &str = "https://c.test/";
const AFTER_CLOSING: [&str; 3] = ["previouslyActive", "tabAbove", "tabBelow"];

fn sharing(windows: usize) -> (World, Vec<WindowId>) {
    let mut w = World::new();
    let ids: Vec<WindowId> = (0..windows).map(|_| w.open()).collect();
    w.set_setting("shareTabsAcrossWindows", true);
    for url in [A, B, C] {
        w.open_tab(&ids[0], url);
    }
    (w, ids)
}

fn at(w: &World, window: &WindowId, url: &str) -> TabId {
    let mut order = w.state.windows[window].tab_ids.iter();
    order
        .find(|id| w.state.tabs[*id].url == url)
        .unwrap_or_else(|| panic!("{window} doesn't list {url}"))
        .clone()
}

fn show(w: &mut World, window: &WindowId, url: &str) {
    let tab = at(w, window, url);
    w.act(Action::ActivateTab { tab });
}

fn focus(w: &mut World, window: &WindowId) {
    let window = window.clone();
    w.act(Action::FocusWindow { window });
}

fn shows_its_page(w: &World, window: &WindowId) -> bool {
    w.state.tabs[&w.active(window)].page.has_page()
}

fn pages_of(w: &World, url: &str) -> usize {
    let tabs = w.state.tabs.values();
    tabs.filter(|t| t.url == url && t.page.has_page()).count()
}

#[test]
fn the_window_in_front_keeps_the_next_page_when_every_window_showed_the_closed_tab() {
    for windows in [2, 3] {
        for pin in [None, Some(TabPin::Row), Some(TabPin::TILE)] {
            for setting in AFTER_CLOSING {
                let (mut w, ids) = sharing(windows);
                w.set_setting("afterClosingTab", setting);
                if pin.is_some() {
                    let tab = at(&w, &ids[0], B);
                    w.set_pin(&tab, pin.clone());
                }
                for window in ids.iter().chain([&ids[0]]) {
                    show(&mut w, window, A);
                    show(&mut w, window, B);
                }
                focus(&mut w, &ids[0]);
                for window in &ids {
                    assert_eq!(w.active_url(window), B);
                }
                let closing = at(&w, &ids[0], B);
                w.close(&[&closing]);
                let next = w.active_url(&ids[0]);
                let why = format!("{windows} windows, {pin:?}, {setting}, then {next}");
                assert_ne!(next, B, "{why}");
                assert!(shows_its_page(&w, &ids[0]), "{why}: only a still picture");
                assert_eq!(pages_of(&w, &next), 1, "{why}");
                assert_eq!(pages_of(&w, B), 0, "{why}");
                check_invariants(&w.state);
            }
        }
    }
}

#[test]
fn a_window_behind_still_takes_a_page_nobody_is_looking_at() {
    let (mut w, ids) = sharing(2);
    w.set_setting("afterClosingTab", "tabAbove");
    show(&mut w, &ids[1], A);
    show(&mut w, &ids[1], B);
    show(&mut w, &ids[0], A);
    show(&mut w, &ids[0], C);
    focus(&mut w, &ids[0]);
    let closing = at(&w, &ids[1], B);
    w.close(&[&closing]);
    assert_eq!(w.active_url(&ids[1]), A);
    assert!(shows_its_page(&w, &ids[1]));
    assert!(shows_its_page(&w, &ids[0]));
}

#[test]
fn the_window_in_front_still_takes_a_page_that_is_shown_behind() {
    let (mut w, ids) = sharing(2);
    w.set_setting("afterClosingTab", "tabAbove");
    show(&mut w, &ids[0], A);
    show(&mut w, &ids[0], B);
    show(&mut w, &ids[1], A);
    focus(&mut w, &ids[0]);
    let closing = at(&w, &ids[0], B);
    w.close(&[&closing]);
    assert_eq!(w.active_url(&ids[0]), A);
    assert!(shows_its_page(&w, &ids[0]));
    assert_eq!(w.active_url(&ids[1]), A, "the window behind keeps its copy");
}

#[test]
fn closing_a_pin_tied_to_an_idle_page_closes_that_page_and_takes_no_page_in_use() {
    for pin in [TabPin::Row, TabPin::TILE] {
        for setting in AFTER_CLOSING {
            let (mut w, ids) = sharing(2);
            w.set_setting("afterClosingTab", setting);
            let tab = at(&w, &ids[0], B);
            w.set_pin(&tab, Some(pin.clone()));
            for (window, url) in [(1, C), (1, A), (1, B), (0, B), (0, A)] {
                show(&mut w, &ids[window], url);
            }
            focus(&mut w, &ids[0]);
            let copy = at(&w, &ids[1], B);
            assert_eq!(w.active(&ids[1]), copy);
            let page =
                ardia_state::pin_share::holder_of_page(w.state.tabs.get(&copy).map(|t| &**t));
            assert_eq!(page, Some(&at(&w, &ids[0], B)), "tied to the idle page");
            w.close(&[&copy]);
            let why = format!("{pin:?}, {setting}, then {}", w.active_url(&ids[1]));
            assert_eq!(pages_of(&w, B), 0, "{why}: the page closes");
            assert_eq!(w.active_url(&ids[0]), A, "{why}");
            assert!(shows_its_page(&w, &ids[0]), "{why}: its page was taken");
            check_invariants(&w.state);
        }
    }
}
