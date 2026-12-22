use ardia_state::model::Orientation;
use ardia_state::settings::SettingsPatch;
use ardia_state::{Action, TabId};
use gpui::{Bounds, Pixels, TestAppContext};

use super::support::{Browser, SteppedClock, apply_settings_and_redraw};
use crate::sidebar::motion_clock;
use crate::site::PAGE_MARGIN;
use crate::site::model::ZOOM_BUBBLE_TIMEOUT_MS;
use crate::window::layout::Rect;

const TOOLBAR: &str = "toolbar";
const SIDEBAR: &str = "sidebar";
const BUBBLE: &str = "site-zoom-panel";

fn open(cx: &mut TestAppContext, pages: usize, address: &str) -> (Browser, Vec<TabId>) {
    let browser = Browser::open(cx);
    browser
        .visual(cx)
        .simulate_resize(gpui::size(gpui::px(1700.), gpui::px(1100.)));
    apply_settings_and_redraw(
        &browser,
        cx,
        SettingsPatch::new().set("addressBar", address),
    );
    let tabs = (0..pages)
        .map(|page| browser.new_tab(cx, &format!("https://pane-{page}.example/")))
        .collect();
    (browser, tabs)
}

fn open_split(
    cx: &mut TestAppContext,
    panes: usize,
    orientation: Orientation,
    address: &str,
) -> (Browser, Vec<TabId>) {
    let (browser, tabs) = open(cx, panes, address);
    browser.split_tabs(cx, tabs.clone(), orientation);
    browser.settle_split_motion(cx);
    browser.redraw(cx);
    (browser, tabs)
}

fn focus(browser: &Browser, cx: &mut TestAppContext, tab: &TabId) {
    browser.act(cx, Action::ActivateTab { tab: tab.clone() });
    browser.redraw(cx);
}

fn page_of(browser: &Browser, cx: &mut TestAppContext) -> Rect {
    browser.view(cx, |view| view.layout.expect("laid out").page())
}

fn pane_of(browser: &Browser, cx: &mut TestAppContext, tab: &TabId) -> Rect {
    let page = page_of(browser, cx);
    browser.view(cx, |view| view.active_pane(page, tab))
}

fn settle(browser: &Browser, cx: &mut TestAppContext) {
    motion_clock::advance(crate::primitives::tokens::duration::LONG);
    browser.redraw(cx);
}

fn zoom(browser: &Browser, cx: &mut TestAppContext) -> Bounds<Pixels> {
    browser.keys(cx, "cmd-=");
    settle(browser, cx);
    browser.drawn(cx, BUBBLE)
}

fn wait_for_the_bubble_to_close(browser: &Browser, cx: &mut TestAppContext) {
    let past_close = std::time::Duration::from_millis(ZOOM_BUBBLE_TIMEOUT_MS + 100);
    motion_clock::advance(past_close);
    cx.executor().advance_clock(past_close);
    cx.run_until_parked();
    settle(browser, cx);
    assert!(browser.bounds(cx, BUBBLE).is_none());
}

fn assert_inside(panel: Bounds<Pixels>, pane: Rect, case: &str) {
    let (left, top) = (f32::from(panel.left()), f32::from(panel.top()));
    let (right, bottom) = (f32::from(panel.right()), f32::from(panel.bottom()));
    assert!(
        left >= pane.x - 0.5
            && right <= pane.right() + 0.5
            && top >= pane.y - 0.5
            && bottom <= pane.bottom() + 0.5,
        "{case}: {panel:?} belongs over {pane:?}"
    );
}

#[gpui::test]
fn the_zoom_bubble_opens_over_the_pane_that_zoomed(cx: &mut TestAppContext) {
    let _clock = SteppedClock::start();
    for address in [TOOLBAR, SIDEBAR] {
        for orientation in [Orientation::Horizontal, Orientation::Vertical] {
            for panes in [2, 3] {
                let (browser, tabs) = open_split(cx, panes, orientation, address);
                for (at, tab) in tabs.iter().enumerate() {
                    let case = format!("{address}, {orientation:?}, pane {at} of {panes}");
                    focus(&browser, cx, tab);
                    let bubble = zoom(&browser, cx);
                    assert_inside(bubble, pane_of(&browser, cx, tab), &case);
                    assert_eq!(zoom(&browser, cx), bubble, "{case}: zooming again");
                    wait_for_the_bubble_to_close(&browser, cx);
                }
            }
        }
    }
}

#[gpui::test]
fn the_zoom_bubble_stays_on_its_pane_until_another_pane_zooms(cx: &mut TestAppContext) {
    let _clock = SteppedClock::start();
    for address in [TOOLBAR, SIDEBAR] {
        let (browser, tabs) = open_split(cx, 3, Orientation::Horizontal, address);
        focus(&browser, cx, &tabs[1]);
        let bubble = zoom(&browser, cx);
        focus(&browser, cx, &tabs[0]);
        settle(&browser, cx);
        assert_eq!(browser.drawn(cx, BUBBLE), bubble, "{address}");
        if address == TOOLBAR {
            let badge = f32::from(browser.drawn(cx, "url-zoom").center().x);
            let pane = pane_of(&browser, cx, &tabs[1]);
            assert!(
                pane.x < badge && badge < pane.right(),
                "the pressed Zoom button stays in the pane that zoomed: {badge} in {pane:?}"
            );
        }
        let moved = zoom(&browser, cx);
        assert_inside(moved, pane_of(&browser, cx, &tabs[0]), address);
        wait_for_the_bubble_to_close(&browser, cx);
    }
}

#[gpui::test]
fn one_page_keeps_the_zoom_bubble_in_its_corner(cx: &mut TestAppContext) {
    let _clock = SteppedClock::start();
    for address in [TOOLBAR, SIDEBAR] {
        let (browser, _) = open(cx, 1, address);
        let bubble = zoom(&browser, cx);
        let page = page_of(&browser, cx);
        let margin = if address == TOOLBAR {
            page.right() - f32::from(bubble.right())
        } else {
            f32::from(bubble.left()) - page.x
        };
        assert!((margin - PAGE_MARGIN).abs() < 0.5, "{address}: {margin}");
        let top = f32::from(bubble.top()) - page.y;
        let gap = ardia_theme::layout::panel::POPOVER_MARGIN;
        assert!((top - gap).abs() < 0.5, "{address}: {top}");
    }
}

#[gpui::test]
fn the_zoom_bubble_fits_the_page_when_its_pane_is_too_small(cx: &mut TestAppContext) {
    let _clock = SteppedClock::start();
    for address in [TOOLBAR, SIDEBAR] {
        for orientation in [Orientation::Horizontal, Orientation::Vertical] {
            let (browser, _) = open(cx, 1, address);
            let whole = zoom(&browser, cx).size;
            let (browser, tabs) = open_split(cx, 3, orientation, address);
            let size = match orientation {
                Orientation::Horizontal => (760., 700.),
                Orientation::Vertical => (1200., 320.),
            };
            let size = gpui::size(gpui::px(size.0), gpui::px(size.1));
            browser.visual(cx).simulate_resize(size);
            browser.settle_split_motion(cx);
            for (at, tab) in tabs.iter().enumerate() {
                let case = format!("{address}, {orientation:?}, pane {at}");
                focus(&browser, cx, tab);
                let bubble = zoom(&browser, cx);
                assert_eq!(bubble.size, whole, "{case}: as large as over one page");
                assert_inside(bubble, page_of(&browser, cx), &case);
                wait_for_the_bubble_to_close(&browser, cx);
            }
        }
    }
}

fn claim_of(browser: &Browser, cx: &mut TestAppContext, tab: &TabId) -> (Rect, f32) {
    let claims = browser.view(cx, |view| view.zoom_claims());
    let of_tab = claims.iter().find(|(owner, _, _)| owner == tab);
    of_tab
        .map(|(_, rect, shift)| (*rect, *shift))
        .unwrap_or_else(|| panic!("no claim for {tab}: {claims:?}"))
}

#[gpui::test]
fn a_fading_bubble_never_takes_the_next_panes_offset(cx: &mut TestAppContext) {
    let _clock = SteppedClock::start();
    let (browser, tabs) = open_split(cx, 2, Orientation::Horizontal, TOOLBAR);
    let find = ardia_state::tabs::FindState {
        open: true,
        query: "q".into(),
        ..Default::default()
    };
    let tab = tabs[1].clone();
    browser.act(cx, Action::SetFind { tab, find });
    focus(&browser, cx, &tabs[0]);
    zoom(&browser, cx);
    let resting = claim_of(&browser, cx, &tabs[0]);
    assert_eq!(resting.1, 0.0, "nothing else is in the left pane's corner");
    focus(&browser, cx, &tabs[1]);
    browser.keys(cx, "cmd-=");
    browser.redraw(cx);
    let next = claim_of(&browser, cx, &tabs[1]);
    assert!(
        next.1 > 0.0,
        "the right pane's bubble sits under its find bar"
    );
    assert_eq!(claim_of(&browser, cx, &tabs[0]), resting);
}

#[gpui::test]
fn a_bubble_opened_from_its_button_fades_where_it_was(cx: &mut TestAppContext) {
    let _clock = SteppedClock::start();
    for panes in [1, 2] {
        let (browser, tabs) = if panes == 1 {
            open(cx, 1, TOOLBAR)
        } else {
            open_split(cx, panes, Orientation::Horizontal, TOOLBAR)
        };
        let always = SettingsPatch::new().set("addressBarButtons", "always");
        apply_settings_and_redraw(&browser, cx, always);
        focus(&browser, cx, &tabs[0]);
        zoom(&browser, cx);
        let corner = claim_of(&browser, cx, &tabs[0]);
        wait_for_the_bubble_to_close(&browser, cx);
        browser.click(cx, "url-zoom");
        settle(&browser, cx);
        let clicked = claim_of(&browser, cx, &tabs[0]);
        assert_ne!(
            clicked.0, corner.0,
            "{panes}: the button isn't in the corner"
        );
        browser.keys(cx, "escape");
        browser.redraw(cx);
        assert_eq!(claim_of(&browser, cx, &tabs[0]), clicked, "{panes} panes");
    }
}
