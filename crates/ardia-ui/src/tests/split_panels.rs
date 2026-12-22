use ardia_state::model::Orientation;
use ardia_state::settings::SettingsPatch;
use ardia_state::windows::Popover;
use ardia_state::{Action, TabId};
use gpui::{Bounds, Pixels, TestAppContext};

use super::support::{Browser, SteppedClock, apply_settings_and_redraw, send_and_park as send};
use crate::host_data::{CastDevice, CastPanel, ExtensionPopupView};
use crate::mock::HostCall;
use crate::msg::Msg;
use crate::sidebar::motion_clock;
use crate::site::model::{BlockedPopupItem, HiddenElement, HiddenList, SitePage, SitePanel};
use crate::site::render::HIDDEN_ELEMENTS_POPOVER;
use crate::window::layout::Rect;

const TOOLBAR: &str = "toolbar";
const SIDEBAR: &str = "sidebar";
const WINDOW: (f32, f32) = (1700., 1100.);

#[derive(Clone, Copy, Debug, PartialEq)]
enum Panel {
    SiteControls,
    BlockedPopups,
    HiddenElements,
    Cast,
    Extension,
}

const PANELS: [Panel; 5] = [
    Panel::SiteControls,
    Panel::BlockedPopups,
    Panel::HiddenElements,
    Panel::Cast,
    Panel::Extension,
];

impl Panel {
    fn selector(self) -> &'static str {
        match self {
            Panel::SiteControls => "site-controls",
            Panel::BlockedPopups => "site-blocked-popups",
            Panel::HiddenElements => "site-hidden-elements",
            Panel::Cast => "cast-popover",
            Panel::Extension => "extension-popup",
        }
    }

    fn popover(self, tab: &TabId) -> Option<Popover> {
        match self {
            Panel::SiteControls => Some(Popover::SiteControls),
            Panel::BlockedPopups => Some(Popover::BlockedPopups),
            Panel::HiddenElements => Some(Popover::Custom(HIDDEN_ELEMENTS_POPOVER.to_owned())),
            Panel::Cast => Some(Popover::Cast(tab.clone(), 1)),
            Panel::Extension => None,
        }
    }

    fn over_its_pane(self, address: &str) -> bool {
        self != Panel::SiteControls || address == TOOLBAR
    }
}

fn settle(browser: &Browser, cx: &mut TestAppContext) {
    motion_clock::advance(crate::primitives::tokens::duration::LONG);
    browser.redraw(cx);
}

fn show(browser: &Browser, cx: &mut TestAppContext, tab: &TabId, panel: Panel) -> Bounds<Pixels> {
    let window = browser.window.clone();
    match panel.popover(tab) {
        Some(popover) => {
            let popover = Some(popover);
            browser.act(cx, Action::SetPopover { window, popover });
        }
        None => {
            let popup = ExtensionPopupView {
                extension_id: "ext-a".into(),
                anchor: None,
                name: "Alpha".into(),
                view: None,
                size: (280.0, 400.0),
                content_scale: None,
                sized: true,
            };
            browser.host.set_extension_popup(window, Some(popup));
        }
    }
    settle(browser, cx);
    browser.drawn(cx, panel.selector())
}

fn close(browser: &Browser, cx: &mut TestAppContext) {
    let window = browser.window.clone();
    browser.host.set_extension_popup(window.clone(), None);
    let popover = None;
    browser.act(cx, Action::SetPopover { window, popover });
    settle(browser, cx);
}

fn fill(browser: &Browser, tab: &TabId, items: usize) {
    let popups = (0..items)
        .map(|n| BlockedPopupItem {
            id: format!("pop-{n}"),
            url: format!("https://ads.example/{n}"),
            origin: "https://pane.example".into(),
        })
        .collect();
    let page = SitePage {
        popups,
        ..SitePage::default()
    };
    browser.host.set_site_page(tab.clone(), Some(page));
    let elements = (0..items)
        .map(|n| HiddenElement {
            filter: format!("pane.example##.ad-{n}"),
            host: "pane.example".into(),
            selector: format!(".ad-{n}"),
            session: false,
        })
        .collect();
    let host = "pane.example".into();
    let panel = SitePanel {
        hidden: Some(HiddenList { host, elements }),
        ..SitePanel::default()
    };
    browser.host.set_site_panel(tab.clone(), panel);
    let devices = (0..items)
        .map(|n| CastDevice {
            id: format!("tv-{n}"),
            name: format!("Room {n}"),
            ..CastDevice::default()
        })
        .collect();
    let cast = CastPanel {
        tab: Some(tab.clone()),
        dialog_id: 1,
        header: String::new(),
        devices,
        permission_rejected: false,
        screen: false,
    };
    browser.host.set_cast_panel(tab.clone(), Some(cast));
}

fn open(cx: &mut TestAppContext, pages: usize, address: &str) -> (Browser, Vec<TabId>) {
    let browser = Browser::open(cx);
    let size = gpui::size(gpui::px(WINDOW.0), gpui::px(WINDOW.1));
    browser.visual(cx).simulate_resize(size);
    let patch = SettingsPatch::new().set("addressBar", address);
    apply_settings_and_redraw(&browser, cx, patch);
    let tabs: Vec<TabId> = (0..pages)
        .map(|page| browser.new_tab(cx, &format!("https://pane-{page}.example/")))
        .collect();
    (browser, tabs)
}

fn open_split(
    cx: &mut TestAppContext,
    orientation: Orientation,
    address: &str,
    sizes: [f64; 2],
) -> (Browser, Vec<TabId>) {
    let (browser, tabs) = open(cx, 2, address);
    browser.split_tabs(cx, tabs.clone(), orientation);
    let state = browser.state();
    let split = state
        .split_of(tabs[0].as_str())
        .expect("a split")
        .id
        .clone();
    let sizes = sizes.to_vec();
    browser.act(cx, Action::ResizeSplit { split, sizes });
    browser.settle_split_motion(cx);
    (browser, tabs)
}

fn focus(browser: &Browser, cx: &mut TestAppContext, tab: &TabId) {
    browser.act(cx, Action::ActivateTab { tab: tab.clone() });
    browser.redraw(cx);
}

fn page_and_pane(browser: &Browser, cx: &mut TestAppContext, tab: &TabId) -> (Rect, Rect) {
    browser.view(cx, |view| {
        let page = view.layout.expect("laid out").page();
        (page, view.active_pane(page, tab))
    })
}

#[gpui::test]
fn every_panel_keeps_its_size_over_a_short_or_narrow_pane(cx: &mut TestAppContext) {
    let _clock = SteppedClock::start();
    for address in [TOOLBAR, SIDEBAR] {
        for items in [1, 12] {
            let (single, tabs) = open(cx, 1, address);
            fill(&single, &tabs[0], items);
            let whole = PANELS.map(|panel| {
                let drawn = show(&single, cx, &tabs[0], panel);
                close(&single, cx);
                drawn.size
            });
            for orientation in [Orientation::Vertical, Orientation::Horizontal] {
                for sizes in [[0.8, 0.2], [0.2, 0.8], [0.5, 0.5]] {
                    let (browser, tabs) = open_split(cx, orientation, address, sizes);
                    for (at, tab) in tabs.iter().enumerate() {
                        focus(&browser, cx, tab);
                        fill(&browser, tab, items);
                        let (page, pane) = page_and_pane(&browser, cx, tab);
                        for (panel, whole) in PANELS.into_iter().zip(whole) {
                            let case = format!(
                                "{panel:?}, {items} items, {address}, {orientation:?} {sizes:?}, pane {at}"
                            );
                            let drawn = show(&browser, cx, tab, panel);
                            close(&browser, cx);
                            assert_eq!(drawn.size, whole, "{case}: smaller than over one page");
                            let (left, top) = (f32::from(drawn.left()), f32::from(drawn.top()));
                            let (right, bottom) =
                                (f32::from(drawn.right()), f32::from(drawn.bottom()));
                            assert!(left >= page.x - 0.5, "{case}: over the sidebar, {drawn:?}");
                            assert!(right <= WINDOW.0 && bottom <= WINDOW.1, "{case}: {drawn:?}");
                            if !panel.over_its_pane(address) {
                                continue;
                            }
                            if f32::from(whole.width) + 40. < pane.w {
                                assert!(
                                    left >= pane.x && right <= pane.right(),
                                    "{case}: {drawn:?} belongs over {pane:?}"
                                );
                            }
                            if f32::from(whole.height) + 80. < pane.h {
                                assert!(
                                    top >= pane.y && bottom <= pane.bottom(),
                                    "{case}: {drawn:?} belongs over {pane:?}"
                                );
                            }
                        }
                    }
                }
            }
        }
    }
}

#[gpui::test]
fn site_controls_stay_beside_the_sidebar_that_holds_their_button(cx: &mut TestAppContext) {
    let _clock = SteppedClock::start();
    let (single, tabs) = open(cx, 1, SIDEBAR);
    let place = show(&single, cx, &tabs[0], Panel::SiteControls);
    for orientation in [Orientation::Vertical, Orientation::Horizontal] {
        let (browser, tabs) = open_split(cx, orientation, SIDEBAR, [0.5, 0.5]);
        for tab in &tabs {
            focus(&browser, cx, tab);
            let drawn = show(&browser, cx, tab, Panel::SiteControls);
            assert_eq!(drawn.origin, place.origin, "{orientation:?}");
            close(&browser, cx);
        }
    }
}

#[gpui::test]
fn native_site_controls_point_at_the_focused_pane(cx: &mut TestAppContext) {
    let _clock = SteppedClock::start();
    for orientation in [Orientation::Vertical, Orientation::Horizontal] {
        let (browser, tabs) = open_split(cx, orientation, TOOLBAR, [0.5, 0.5]);
        browser.host.set_native_popovers(true);
        for tab in &tabs {
            focus(&browser, cx, tab);
            browser.host.take_calls();
            send(&browser, cx, Msg::TogglePopover(Popover::SiteControls));
            browser.redraw(cx);
            let calls = browser.host.take_calls().into_iter();
            let mut shown = calls.filter_map(|call| match call {
                HostCall::ShowPopover(json) => {
                    serde_json::from_str::<serde_json::Value>(&json).ok()
                }
                _ => None,
            });
            let shown = shown.next_back().expect("a native popover");
            let at = |axis: usize| shown["anchor"][axis].as_f64().expect("an anchor") as f32;
            let (_, pane) = page_and_pane(&browser, cx, tab);
            let (x, y) = (at(0), at(1));
            assert!(pane.x <= x && x <= pane.right(), "{x} in {pane:?}");
            assert!(pane.y <= y && y <= pane.bottom(), "{y} in {pane:?}");
            send(&browser, cx, Msg::TogglePopover(Popover::SiteControls));
            browser.redraw(cx);
        }
    }
}
