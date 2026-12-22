use crate::common::{World, check_invariants, lost_for_good};
use ardia_state::actions::{Action, GroupPatch};
use ardia_state::ids::{GroupId, TabId, WindowId};
use ardia_state::windows::WindowKind;

const PAGES: [&str; 3] = [
    "https://one.example/",
    "https://two.example/",
    "https://three.example/",
];

struct Setup {
    w: World,
    window: WindowId,
    tabs: Vec<TabId>,
}

fn setup(kind: WindowKind) -> Setup {
    let mut w = World::new();
    w.open();
    let window = w
        .act(Action::OpenWindow {
            kind,
            profile: None,
            url: Some("https://start.example/".into()),
            frame: None,
        })
        .window
        .expect("a window");
    let tabs = PAGES.iter().map(|url| w.open_tab(&window, url)).collect();
    let start = w.order(&window)[0].clone();
    w.act(Action::ActivateTab { tab: start });
    Setup { w, window, tabs }
}

impl Setup {
    fn group(&mut self) -> GroupId {
        self.w
            .act(Action::CreateGroup {
                tabs: self.tabs.clone(),
                name: "Reading".into(),
            })
            .group
            .expect("a group")
    }

    fn pages_open(&self) -> usize {
        let open = self.w.urls(&self.window);
        PAGES
            .iter()
            .filter(|page| open.iter().any(|url| url == *page))
            .count()
    }

    fn close_and_reopen(mut self, name: &str, action: Action) -> Self {
        let before = self.w.state.clone();
        self.w.act(action.clone());
        check_invariants(&self.w.state);
        assert_eq!(self.pages_open(), 0, "{name} closes every page");
        let lost = lost_for_good(&before, &action, &self.w.state, self.w.now);
        assert!(lost.is_empty(), "{name} lost {lost:?} for good");
        while self.pages_open() < PAGES.len() {
            self.w
                .try_act(Action::ReopenClosed {
                    window: Some(self.window.clone()),
                })
                .unwrap_or_else(|e| panic!("{name}: {} pages back, then {e}", self.pages_open()));
            check_invariants(&self.w.state);
        }
        self
    }
}

#[test]
fn every_way_to_close_tabs_lets_them_be_reopened() {
    for kind in [WindowKind::Main, WindowKind::Incognito] {
        let named = |name: &str| format!("{name} in a {kind:?} window");
        let s = setup(kind);
        let close = Action::CloseTabs {
            tabs: s.tabs.clone(),
            last_closes_window: true,
        };
        s.close_and_reopen(&named("close"), close);

        let s = setup(kind);
        let clear = Action::ClearUnpinned {
            window: s.window.clone(),
        };
        s.close_and_reopen(&named("clear"), clear);

        let mut s = setup(kind);
        let group = s.group();
        let s = s.close_and_reopen(&named("close group"), Action::CloseGroup { group });
        let names: Vec<_> = s.w.state.groups.values().map(|g| g.name.clone()).collect();
        assert_eq!(names, ["Reading"], "{}", named("the group comes back once"));
    }
}

#[test]
fn a_tab_removed_from_a_shared_folder_comes_back_as_an_ordinary_tab() {
    for pinned in [false, true] {
        let mut s = setup(WindowKind::Main);
        let group = s.group();
        s.w.act(Action::UpdateGroup {
            group: group.clone(),
            patch: GroupPatch {
                pinned: Some(pinned),
                ..GroupPatch::default()
            },
        });
        let kept = s.w.open_tab(&s.window, "https://kept.example/");
        s.w.act(Action::AddToGroup {
            group: group.clone(),
            tabs: vec![kept.clone()],
        });
        let removal = Action::CloseSyncedTabs {
            tabs: s.tabs.clone(),
        };
        let s = s.close_and_reopen(&format!("shared removal, pinned {pinned}"), removal);
        assert_eq!(
            s.w.state.groups[&group].tab_ids,
            [kept],
            "reopening never puts the tab back in the shared folder"
        );
    }
}

#[test]
fn an_empty_shared_folder_row_leaves_no_entry() {
    for url in ["", "about:blank"] {
        let mut s = setup(WindowKind::Main);
        let blank = s.w.open_tab(&s.window, url);
        assert_eq!(s.w.state.tabs[&blank].url, url);
        s.w.act(Action::CloseSyncedTabs { tabs: vec![blank] });
        assert!(s.w.state.closed.tabs.is_empty(), "{url:?}");
    }
}
