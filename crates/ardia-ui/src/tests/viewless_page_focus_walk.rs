use ardia_state::TabId;
use ardia_state::windows::Popover;
use gpui::{TestAppContext, point, px};

use super::support::{Browser, activate, advance_frames as frames, send_and_park as send};
use crate::msg::{MenuTarget, Msg};

const STEPS: usize = 3;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Step {
    First,
    Second,
    Commit,
    Popover,
    ClosePopover,
    Menu,
    CloseMenu,
    LeaveWindow,
    Frame,
}

const ALL: [Step; 9] = [
    Step::First,
    Step::Second,
    Step::Commit,
    Step::Popover,
    Step::ClosePopover,
    Step::Menu,
    Step::CloseMenu,
    Step::LeaveWindow,
    Step::Frame,
];

fn take(browser: &Browser, cx: &mut TestAppContext, tabs: &[TabId; 2], step: Step) {
    match step {
        Step::First => browser.activate_tab(cx, &tabs[0]),
        Step::Second => browser.activate_tab(cx, &tabs[1]),
        Step::Commit => {
            let shown = browser.active();
            browser.host.commit_document(browser.window.clone(), shown);
            cx.run_until_parked();
        }
        Step::Popover => browser.set_popover(cx, Some(Popover::Downloads)),
        Step::ClosePopover => browser.set_popover(cx, None),
        Step::Menu => {
            let target = MenuTarget::Tab(browser.active());
            send(
                browser,
                cx,
                Msg::Menu(Some((target, point(px(60.), px(80.))))),
            );
        }
        Step::CloseMenu => send(browser, cx, Msg::Menu(None)),
        Step::LeaveWindow => browser.visual(cx).deactivate_window(),
        Step::Frame => frames(browser, cx, 1),
    }
}

fn popover_open(browser: &Browser) -> bool {
    browser
        .state()
        .window(browser.window.as_str())
        .is_some_and(|window| window.chrome.popover.is_some())
}

fn undo(browser: &Browser, cx: &mut TestAppContext, path: &[Step]) {
    if path.contains(&Step::LeaveWindow) {
        activate(cx, browser.handle.into());
    }
    let menu = path
        .iter()
        .rfind(|step| matches!(step, Step::Menu | Step::CloseMenu));
    if menu == Some(&Step::Menu) {
        send(browser, cx, Msg::Menu(None));
    }
    if popover_open(browser) {
        frames(browser, cx, 1);
        let before = browser.host.page_focus_asks().len();
        frames(browser, cx, 3);
        assert_eq!(
            browser.host.page_focus_asks().len(),
            before,
            "an open popover keeps the keyboard: {path:?}"
        );
    }
    browser.set_popover(cx, None);
    frames(browser, cx, 6);
}

#[gpui::test]
fn a_page_switched_to_gets_the_keyboard_once_nothing_covers_it(cx: &mut TestAppContext) {
    let browser = Browser::open_with(cx, |host| host.enable_viewless_page_slots());
    activate(cx, browser.handle.into());
    let tabs = [
        browser.new_tab(cx, "https://first.example/"),
        browser.new_tab(cx, "https://second.example/"),
    ];
    browser.redraw(cx);
    browser.settle_rows(cx);
    undo(&browser, cx, &[]);
    let mut owed = 0;
    for code in 0..ALL.len().pow(STEPS as u32) {
        let path: Vec<Step> = (0..STEPS)
            .map(|at| ALL[code / ALL.len().pow(at as u32) % ALL.len()])
            .collect();
        browser.activate_tab(cx, &tabs[1]);
        undo(&browser, cx, &[]);
        let mut asked_before = None;
        for step in &path {
            let shown = browser.active();
            let before = browser.host.page_focus_asks().len();
            take(&browser, cx, &tabs, *step);
            if browser.active() != shown {
                asked_before = Some(before);
            }
        }
        undo(&browser, cx, &path);
        let Some(before) = asked_before else {
            continue;
        };
        owed += 1;
        let asks = browser.host.page_focus_asks().split_off(before);
        assert_eq!(
            asks.last(),
            Some(&browser.active()),
            "the shown page gets the keyboard: {path:?}, asks {asks:?}"
        );
    }
    assert!(owed > 200, "only {owed} paths owed a page the keyboard");
}

#[gpui::test]
fn a_page_switched_to_under_a_popover_waits_for_it_to_close(cx: &mut TestAppContext) {
    let browser = Browser::open_with(cx, |host| host.enable_viewless_page_slots());
    activate(cx, browser.handle.into());
    let first = browser.new_tab(cx, "https://first.example/");
    browser.new_tab(cx, "https://second.example/");
    frames(&browser, cx, 4);
    browser.set_popover(cx, Some(Popover::Downloads));
    let before = browser.host.page_focus_asks().len();
    browser.activate_tab(cx, &first);
    frames(&browser, cx, 6);
    assert!(
        browser.host.page_focus_asks().split_off(before).is_empty(),
        "an open popover keeps the keyboard"
    );
    browser.set_popover(cx, None);
    frames(&browser, cx, 6);
    assert_eq!(
        browser.host.page_focus_asks().split_off(before),
        vec![first],
        "closing it hands the page the keyboard once"
    );
}

#[gpui::test]
fn a_popover_opened_again_right_away_still_owes_the_page_the_keyboard(cx: &mut TestAppContext) {
    for between in 0..4 {
        let browser = Browser::open_with(cx, |host| host.enable_viewless_page_slots());
        activate(cx, browser.handle.into());
        let first = browser.new_tab(cx, "https://first.example/");
        browser.new_tab(cx, "https://second.example/");
        frames(&browser, cx, 4);
        browser.set_popover(cx, Some(Popover::Downloads));
        browser.activate_tab(cx, &first);
        frames(&browser, cx, 6);
        browser.set_popover(cx, None);
        frames(&browser, cx, between);
        browser.set_popover(cx, Some(Popover::Downloads));
        frames(&browser, cx, 6);
        browser.set_popover(cx, None);
        frames(&browser, cx, 6);
        assert_eq!(
            browser.host.page_focus_asks().last(),
            Some(&first),
            "{between} frames in between"
        );
    }
}
