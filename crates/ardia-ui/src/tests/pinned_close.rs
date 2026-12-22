use crate::host::UiHost;
use ardia_state::TabId;
use ardia_state::actions::Action;
use ardia_state::model::TabPin;
use ardia_state::windows::WindowKind;
use gpui::{Modifiers, MouseButton, TestAppContext};

use super::support::Browser;

fn send(browser: &Browser, cx: &mut TestAppContext, msg: crate::msg::Msg) {
    browser.update(cx, |view, window, cx| view.handle(msg, window, cx));
    cx.run_until_parked();
}

fn toasts(browser: &Browser) -> Vec<ardia_state::windows::Toast> {
    browser
        .state()
        .window(browser.window.as_str())
        .expect("window")
        .chrome
        .toasts
        .iter()
        .cloned()
        .collect()
}

#[gpui::test]
fn closing_a_closed_pinned_row_removes_it_with_an_undo_toast(cx: &mut TestAppContext) {
    let browser = Browser::open(cx);
    let keep = browser.active();
    let row = browser.new_tab(cx, "https://row.example/");
    browser.set_pin(cx, &row, Some(TabPin::Row));
    browser.activate_tab(cx, &keep);
    send(&browser, cx, crate::msg::Msg::PressTabClose(row.clone()));
    assert!(
        browser.state().tab(row.as_str()).is_some(),
        "the first press unloads it"
    );
    assert!(toasts(&browser).is_empty());
    send(&browser, cx, crate::msg::Msg::PressTabClose(row.clone()));
    assert!(browser.state().tab(row.as_str()).is_none());
    let shown = toasts(&browser);
    assert_eq!(shown.len(), 1);
    assert_eq!(shown[0].message, "Removed Pinned Tab");
    assert_eq!(shown[0].icon.as_deref(), Some("pin.slash"));
    send(
        &browser,
        cx,
        crate::msg::Msg::ToastAction {
            id: shown[0].id,
            command: "undoClearTabs".into(),
        },
    );
    let state = browser.state();
    assert!(
        state
            .tabs
            .values()
            .any(|t| t.url == "https://row.example/" && t.pin == Some(TabPin::Row))
    );
}

#[gpui::test]
fn collapsing_pinned_rows_keeps_only_the_selected_one(cx: &mut TestAppContext) {
    let browser = Browser::open(cx);
    let keep = browser.active();
    let first = browser.new_tab(cx, "https://first.example/");
    let second = browser.new_tab(cx, "https://second.example/");
    for tab in [&first, &second] {
        browser.set_pin(cx, tab, Some(TabPin::Row));
    }
    browser.activate_tab(cx, &keep);
    browser.redraw(cx);
    let row = |tab: &ardia_state::TabId| -> &'static str {
        Box::leak(format!("tab-row:{}", tab.as_str()).into_boxed_str())
    };
    assert!(browser.bounds(cx, row(&first)).is_some());
    let profile = browser.profile();
    browser.act(
        cx,
        Action::UpdateProfile {
            profile,
            patch: ardia_state::ProfilePatch {
                pinned_collapsed: Some(true),
                ..ardia_state::ProfilePatch::default()
            },
        },
    );
    browser.redraw(cx);
    let kept = [&first, &second]
        .into_iter()
        .filter(|tab| browser.bounds(cx, row(tab)).is_some())
        .count();
    assert_eq!(kept, 1, "only the last used pinned tab stays");
    assert!(browser.bounds(cx, "clear-divider").is_some());
    browser.activate_tab(cx, &second);
    browser.redraw(cx);
    assert!(browser.bounds(cx, row(&first)).is_none());
    assert!(browser.bounds(cx, row(&second)).is_some());
}

struct FoldedPins {
    browser: Browser,
    today: ardia_state::TabId,
    first: ardia_state::TabId,
    second: ardia_state::TabId,
    at: std::cell::Cell<ardia_state::model::Millis>,
}

impl FoldedPins {
    fn open(cx: &mut TestAppContext) -> Self {
        Self::pinned_by(cx, |browser, cx, tabs| {
            for tab in tabs {
                browser.act(
                    cx,
                    Action::SetPin {
                        tab,
                        pin: Some(TabPin::Row),
                    },
                );
            }
        })
    }

    fn grouped(cx: &mut TestAppContext) -> Self {
        Self::pinned_by(cx, |browser, cx, tabs| {
            browser.group_tabs(cx, tabs.to_vec(), "Reading", true);
        })
    }

    fn pinned_by(
        cx: &mut TestAppContext,
        pin: impl FnOnce(&Browser, &mut TestAppContext, [ardia_state::TabId; 2]),
    ) -> Self {
        let browser = Browser::open(cx);
        let today = browser.active();
        let first = browser.new_tab(cx, "https://first.example/");
        let second = browser.new_tab(cx, "https://second.example/");
        pin(&browser, cx, [first.clone(), second.clone()]);
        let latest = browser
            .state()
            .tabs
            .values()
            .map(|t| t.last_active_at)
            .max()
            .unwrap_or(0);
        let pins = Self {
            browser,
            today,
            first,
            second,
            at: std::cell::Cell::new(latest),
        };
        pins.activate(cx, &pins.second);
        let profile = pins
            .browser
            .state()
            .window(pins.browser.window.as_str())
            .expect("window")
            .profile_id
            .clone();
        pins.browser.act(
            cx,
            Action::UpdateProfile {
                profile,
                patch: ardia_state::ProfilePatch {
                    pinned_collapsed: Some(true),
                    ..ardia_state::ProfilePatch::default()
                },
            },
        );
        pins
    }

    fn activate(&self, cx: &mut TestAppContext, tab: &ardia_state::TabId) {
        self.at.set(self.at.get() + 1_000);
        self.browser
            .host
            .store()
            .dispatch_at(Action::ActivateTab { tab: tab.clone() }, self.at.get())
            .expect("the tab shows");
        cx.run_until_parked();
        self.browser.redraw(cx);
    }

    fn fold_group(&self, cx: &mut TestAppContext, collapsed: bool) {
        if !crate::sidebar::motion_clock::stepped() {
            crate::sidebar::motion_clock::step_by_hand();
        }
        let group = self
            .browser
            .state()
            .group_of(self.first.as_str())
            .map(|g| g.id.clone())
            .expect("a pinned group");
        self.browser.act(
            cx,
            Action::UpdateGroup {
                group,
                patch: ardia_state::GroupPatch {
                    collapsed: Some(collapsed),
                    ..ardia_state::GroupPatch::default()
                },
            },
        );
        self.browser.redraw(cx);
        crate::sidebar::motion_clock::advance(crate::sidebar::group_list::motion::FOLD * 2);
        self.browser.redraw(cx);
        self.browser.settle_rows(cx);
    }

    fn shown(&self, cx: &mut TestAppContext) -> [bool; 2] {
        [self.shows(cx, &self.first), self.shows(cx, &self.second)]
    }

    fn shows(&self, cx: &mut TestAppContext, tab: &ardia_state::TabId) -> bool {
        let row: &'static str = Box::leak(format!("tab-row:{}", tab.as_str()).into_boxed_str());
        self.browser.bounds(cx, row).is_some()
    }
}

#[gpui::test]
fn a_folded_pinned_section_keeps_the_last_pinned_tab_after_switching_to_today(
    cx: &mut TestAppContext,
) {
    let pins = FoldedPins::open(cx);
    assert!(pins.shows(cx, &pins.second));
    pins.activate(cx, &pins.today);
    assert!(
        pins.shows(cx, &pins.second),
        "the pinned tab you just left stays under the folded section"
    );
    assert!(!pins.shows(cx, &pins.first));
}

#[gpui::test]
fn a_folded_pinned_section_swaps_its_kept_tab_when_another_pin_is_used(cx: &mut TestAppContext) {
    let pins = FoldedPins::open(cx);
    pins.activate(cx, &pins.today);
    pins.activate(cx, &pins.first);
    pins.activate(cx, &pins.today);
    assert!(pins.shows(cx, &pins.first));
    assert!(
        !pins.shows(cx, &pins.second),
        "only the most recently used pinned tab stays"
    );
}

#[gpui::test]
fn a_folded_pinned_section_drops_its_kept_tab_once_that_tab_is_closed(cx: &mut TestAppContext) {
    let pins = FoldedPins::open(cx);
    pins.activate(cx, &pins.today);
    assert!(pins.shows(cx, &pins.second));
    send(
        &pins.browser,
        cx,
        crate::msg::Msg::PressTabClose(pins.second.clone()),
    );
    pins.browser.redraw(cx);
    assert!(
        pins.browser.state().tab(pins.second.as_str()).is_some(),
        "the press closes the pinned tab and keeps its row"
    );
    assert!(!pins.shows(cx, &pins.second));
    assert!(!pins.shows(cx, &pins.first));
}

#[gpui::test]
fn a_folded_pinned_section_keeps_the_active_tab_of_a_pinned_group(cx: &mut TestAppContext) {
    let pins = FoldedPins::grouped(cx);
    pins.fold_group(cx, false);
    assert_eq!(pins.shown(cx), [true, true], "group open");
    pins.fold_group(cx, true);
    assert_eq!(pins.shown(cx), [false, true], "group folded");
}

#[gpui::test]
fn a_folded_pinned_section_keeps_the_last_used_tab_of_a_pinned_group_after_switching_to_today(
    cx: &mut TestAppContext,
) {
    let pins = FoldedPins::grouped(cx);
    pins.activate(cx, &pins.today);
    pins.fold_group(cx, false);
    assert_eq!(pins.shown(cx), [true, true], "group open");
    pins.fold_group(cx, true);
    assert_eq!(pins.shown(cx), [false, true], "group folded");
}

fn top_apps_held_by_an_earlier_window(cx: &mut TestAppContext) -> (Browser, [TabId; 2]) {
    cx.update(crate::bind_global_keybindings);
    let host = crate::mock::MockUiHost::fresh();
    let holder = host
        .open_window(WindowKind::Main, Some("https://front.example/"))
        .expect("the first window");
    let store = host.store();
    let front = store
        .snapshot()
        .active_tab(holder.as_str())
        .map(|t| t.id.clone())
        .expect("its tab");
    let pages = ["https://mail.example/", "https://chat.example/"].map(|url| {
        let tab = store
            .dispatch(Action::NewTab {
                window: holder.clone(),
                tab: ardia_state::NewTab {
                    url: Some(url.to_owned()),
                    ..ardia_state::NewTab::default()
                },
            })
            .expect("a tab")
            .tab
            .expect("its id");
        store
            .dispatch(Action::SetPin {
                tab: tab.clone(),
                pin: Some(TabPin::TILE),
            })
            .expect("pinned");
        tab
    });
    store
        .dispatch(Action::ActivateTab { tab: front })
        .expect("the Top Apps go behind");
    let here = host
        .open_window(WindowKind::Main, Some("https://here.example/"))
        .expect("a second window");
    let browser = Browser::show(cx, host, here);
    browser.redraw(cx);
    for page in &pages {
        let copy = copy_here(&browser, page);
        assert!(browser.state().tabs[&copy].page.is_asleep());
        assert!(!ardia_state::pin_share::is_page_unloaded(
            &browser.state(),
            &copy
        ));
        assert!(runs(&browser, page));
    }
    (browser, pages)
}

fn copy_here(browser: &Browser, page: &TabId) -> TabId {
    browser
        .state()
        .tabs
        .values()
        .find(|t| t.window_id == browser.window && t.pin_key() == page.as_str())
        .map(|t| t.id.clone())
        .expect("this window lists the Top App")
}

fn runs(browser: &Browser, page: &TabId) -> bool {
    browser
        .state()
        .tabs
        .values()
        .any(|t| t.pin_key() == page.as_str() && t.page.has_page())
}

fn middle_click(browser: &Browser, cx: &mut TestAppContext, tab: &TabId) {
    cx.executor().advance_clock(super::support::CLICK_REACH);
    browser.redraw(cx);
    let tile = super::support::tab_selector("tile", tab);
    let at = browser.drawn(cx, tile).center();
    let mut visual = browser.visual(cx);
    visual.simulate_mouse_down(at, MouseButton::Middle, Modifiers::none());
    visual.run_until_parked();
    visual.simulate_mouse_up(at, MouseButton::Middle, Modifiers::none());
    visual.run_until_parked();
}

#[gpui::test]
fn a_middle_click_on_a_top_app_closes_the_idle_page_an_earlier_window_holds(
    cx: &mut TestAppContext,
) {
    let (browser, [mail, chat]) = top_apps_held_by_an_earlier_window(cx);
    let copy = copy_here(&browser, &mail);
    middle_click(&browser, cx, &copy);
    assert!(!runs(&browser, &mail));
    assert!(runs(&browser, &chat), "only the clicked Top App closes");
}

#[gpui::test]
fn a_middle_click_on_a_top_app_leaves_the_page_an_earlier_window_shows(cx: &mut TestAppContext) {
    let (browser, [mail, _]) = top_apps_held_by_an_earlier_window(cx);
    browser.activate_tab(cx, &mail);
    let copy = copy_here(&browser, &mail);
    middle_click(&browser, cx, &copy);
    assert!(runs(&browser, &mail));
}

#[gpui::test]
fn close_tab_on_selected_top_apps_closes_the_idle_pages_an_earlier_window_holds(
    cx: &mut TestAppContext,
) {
    let (browser, pages) = top_apps_held_by_an_earlier_window(cx);
    let copies = pages.iter().map(|page| copy_here(&browser, page)).collect();
    browser.select_tabs(cx, copies);
    browser.run(cx, "closeTab");
    for page in &pages {
        assert!(!runs(&browser, page));
    }
}
