use crate::common::{World, check_invariants};
use ardia_state::actions::{Action, PageUpdate};
use ardia_state::model::{Orientation, PageKind, TabPin};
use ardia_state::saved_layout::{LayoutTab, SavedLayout};
use ardia_state::tab_use::TabUse;
use ardia_state::{TabId, WindowId};

const HOME: &str = "https://app.example/";
const AWAY: &str = "https://app.example/settings";

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Place {
    Behind,
    Shown,
    ShownSplit,
    SplitBehind,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Busy {
    Idle,
    Audible,
    Using(TabUse),
}

const PLACES: [Place; 4] = [
    Place::Behind,
    Place::Shown,
    Place::ShownSplit,
    Place::SplitBehind,
];

const BUSY: [Busy; 6] = [
    Busy::Idle,
    Busy::Audible,
    Busy::Using(TabUse::PICTURE_IN_PICTURE),
    Busy::Using(TabUse::PLAYING),
    Busy::Using(TabUse::CAPTURING),
    Busy::Using(TabUse::SHARING),
];

struct Shared {
    w: World,
    first: WindowId,
    second: WindowId,
    front: TabId,
    page: TabId,
    copy: TabId,
}

fn activate(w: &mut World, tab: &TabId) {
    w.act(Action::ActivateTab { tab: tab.clone() });
}

fn go_to(w: &mut World, tab: &TabId, url: &str) {
    w.act(Action::UpdatePage {
        tab: tab.clone(),
        update: PageUpdate {
            url: Some(url.into()),
            ..PageUpdate::default()
        },
    });
}

fn copy_in(w: &World, window: &WindowId, key: &str) -> TabId {
    w.order(window)
        .into_iter()
        .find(|id| w.state.tabs[id].pin_key() == key)
        .expect("the window lists the pin")
}

fn live_pages(w: &World, key: &str) -> usize {
    w.state
        .tabs
        .values()
        .filter(|t| t.pin_key() == key && t.page.has_page())
        .count()
}

impl Shared {
    fn new(pin: TabPin, across_windows: bool) -> Shared {
        let mut w = World::new();
        w.set_setting("shareTabsAcrossWindows", across_windows);
        let first = w.open();
        let front = w.open_tab(&first, "https://front.example/");
        let page = w.open_tab(&first, HOME);
        w.set_pin(&page, Some(pin));
        activate(&mut w, &page);
        let second = w.open();
        let copy = copy_in(&w, &second, page.as_str());
        assert_ne!(copy, page);
        assert_eq!(w.state.tabs[&copy].page.kind, PageKind::Asleep);
        assert!(w.state.tabs[&page].page.has_page());
        activate(&mut w, &front);
        Shared {
            w,
            first,
            second,
            front,
            page,
            copy,
        }
    }

    fn key(&self) -> &str {
        self.page.as_str()
    }

    fn place(&mut self, place: Place, pin: TabPin) {
        match place {
            Place::Behind => {}
            Place::Shown => activate(&mut self.w, &self.page),
            Place::ShownSplit | Place::SplitBehind => {
                let beside = self.w.open_tab(&self.first, "https://beside.example/");
                self.w.set_pin(&beside, Some(pin));
                self.w.act(Action::SplitTabs {
                    tabs: vec![self.page.clone(), beside],
                    orientation: Orientation::Horizontal,
                });
                assert!(self.w.state.split_of(self.page.as_str()).is_some());
                let shown = if place == Place::ShownSplit {
                    self.page.clone()
                } else {
                    self.front.clone()
                };
                activate(&mut self.w, &shown);
            }
        }
    }

    fn keep_busy(&mut self, busy: Busy) {
        let mut update = PageUpdate::default();
        match busy {
            Busy::Idle => return,
            Busy::Audible => update.audible = Some(true),
            Busy::Using(using) => update.in_use = Some(using),
        }
        self.w.act(Action::UpdatePage {
            tab: self.page.clone(),
            update,
        });
    }

    fn close_copy(&mut self) {
        self.w.close(&[&self.copy]);
        check_invariants(&self.w.state);
    }
}

#[test]
fn closing_a_sleeping_copy_closes_its_page_only_when_no_window_uses_it() {
    for pin in [TabPin::TILE, TabPin::Row] {
        for across_windows in [false, true] {
            for place in PLACES {
                for busy in BUSY {
                    let case = format!("{pin:?} {across_windows} {place:?} {busy:?}");
                    let mut s = Shared::new(pin.clone(), across_windows);
                    s.place(place, pin.clone());
                    s.keep_busy(busy);
                    let shown = s.w.active(&s.first);
                    let before = s.w.state.tabs[&s.page].clone();
                    let recorded = s.w.state.closed.tabs.len();
                    s.close_copy();
                    let used = place != Place::Behind || busy != Busy::Idle;
                    assert_eq!(live_pages(&s.w, s.key()), usize::from(used), "{case}");
                    if used {
                        assert_eq!(s.w.state.tabs[&s.page], before, "{case}");
                    }
                    assert_eq!(
                        s.w.state.closed.tabs.len(),
                        recorded + usize::from(!used),
                        "{case}: one entry for one closed page"
                    );
                    assert_eq!(s.w.active(&s.first), shown, "{case}");
                    for window in [&s.first, &s.second] {
                        let kept = copy_in(&s.w, window, s.key());
                        assert_eq!(
                            s.w.state.tabs[&kept].pin.as_ref(),
                            Some(&pin),
                            "{case}: the pin stays"
                        );
                    }
                }
            }
        }
    }
}

#[test]
fn unload_still_closes_a_shared_page_another_window_shows() {
    for busy in BUSY {
        let mut s = Shared::new(TabPin::TILE, false);
        s.place(Place::Shown, TabPin::TILE);
        s.keep_busy(busy);
        s.w.act(Action::UnloadTopApp {
            tab: s.copy.clone(),
        });
        assert_eq!(live_pages(&s.w, s.key()), 0, "{busy:?}");
        check_invariants(&s.w.state);
    }
}

#[test]
fn closing_a_frozen_copy_still_closes_the_page_the_other_window_shows() {
    let mut s = Shared::new(TabPin::TILE, false);
    s.place(Place::Shown, TabPin::TILE);
    activate(&mut s.w, &s.copy);
    assert_eq!(s.w.active(&s.second), s.page, "the page moved here");
    let frozen = copy_in(&s.w, &s.first, s.key());
    assert_eq!(
        s.w.state.tabs[&frozen].page.kind,
        PageKind::Frozen {
            holder: s.page.clone()
        }
    );
    s.w.close(&[&frozen]);
    assert_eq!(live_pages(&s.w, s.key()), 0);
    check_invariants(&s.w.state);
}

#[test]
fn a_window_still_showing_the_frozen_picture_keeps_the_page() {
    let mut s = Shared::new(TabPin::TILE, false);
    s.place(Place::Shown, TabPin::TILE);
    let elsewhere = s.w.open_tab(&s.second, "https://elsewhere.example/");
    activate(&mut s.w, &s.copy);
    activate(&mut s.w, &elsewhere);
    let frozen = copy_in(&s.w, &s.first, s.key());
    assert_eq!(s.w.active(&s.first), frozen);
    let third = s.w.open();
    let asleep = copy_in(&s.w, &third, s.key());
    assert_eq!(s.w.state.tabs[&asleep].page.kind, PageKind::Asleep);
    s.w.close(&[&asleep]);
    assert_eq!(live_pages(&s.w, s.key()), 1);
    activate(&mut s.w, &s.front);
    s.w.close(&[&asleep]);
    assert_eq!(live_pages(&s.w, s.key()), 0);
    check_invariants(&s.w.state);
}

#[test]
fn closing_a_copy_that_is_asleep_everywhere_records_nothing() {
    let mut s = Shared::new(TabPin::TILE, false);
    s.w.close(&[&s.page]);
    let recorded = s.w.state.closed.tabs.len();
    s.close_copy();
    assert_eq!(live_pages(&s.w, s.key()), 0);
    assert_eq!(s.w.state.closed.tabs.len(), recorded);
}

#[test]
fn reopening_brings_the_closed_page_back_once() {
    let mut s = Shared::new(TabPin::TILE, false);
    s.close_copy();
    assert_eq!(live_pages(&s.w, s.key()), 0);
    s.w.act(Action::ReopenClosed {
        window: Some(s.second.clone()),
    });
    let back = copy_in(&s.w, &s.first, s.key());
    assert_eq!(s.w.active(&s.first), back, "it returns where it was open");
    assert_eq!(s.w.state.tabs[&back].url, HOME);
    assert!(!s.w.state.tabs[&back].page.is_asleep());
    check_invariants(&s.w.state);
}

#[test]
fn every_copy_reopens_at_the_page_it_was_closed_on_when_the_pin_keeps_it() {
    for reopens_home in [true, false] {
        let mut s = Shared::new(TabPin::TILE, false);
        s.w.set_setting("pinnedTabsReopenAtPinnedUrl", reopens_home);
        go_to(&mut s.w, &s.page, AWAY);
        assert_eq!(s.w.state.tabs[&s.copy].url, HOME);
        s.close_copy();
        assert_eq!(live_pages(&s.w, s.key()), 0);
        let want = if reopens_home { HOME } else { AWAY };
        for window in [&s.first, &s.second] {
            let kept = copy_in(&s.w, window, s.key());
            assert_eq!(s.w.state.tabs[&kept].url, want, "{reopens_home}");
        }
    }
}

#[test]
fn restoring_a_layout_over_a_window_leaves_the_pages_other_windows_hold() {
    let mut s = Shared::new(TabPin::TILE, false);
    s.w.act(Action::RestoreLayout {
        window: s.second.clone(),
        layout: Box::new(SavedLayout {
            tabs: vec![LayoutTab {
                url: "https://layout.example/".into(),
                ..LayoutTab::default()
            }],
            ..SavedLayout::default()
        }),
        close_others: true,
    });
    assert_eq!(live_pages(&s.w, s.key()), 1);
    check_invariants(&s.w.state);
}
