use ardia_state::TabId;
use gpui::{Context, Window};

use super::{BrowserWindowView, FocusRestore};

#[derive(Default)]
pub(super) struct OwedPageFocus(Option<TabId>);

impl BrowserWindowView {
    fn overlay_covers_page(&self) -> bool {
        self.overlay_state.occludes_page
            || self
                .state
                .window(self.window_id.as_str())
                .is_some_and(|browser| browser.chrome.popover.is_some())
    }

    pub(super) fn owe_page_focus(&mut self, tab: &TabId) -> bool {
        let owes = !self.removed && !self.menu_blocks_commit_focus() && self.overlay_covers_page();
        if owes {
            self.owed_page_focus.0 = Some(tab.clone());
        }
        owes
    }

    pub(super) fn owe_dropped_page_focus(&mut self, tab: &TabId) {
        if !self.owe_page_focus(tab)
            && self.menu_or_prompt_holds_keys()
            && !self.commit_refocus_after_menu.contains(tab)
        {
            self.commit_refocus_after_menu.push(tab.clone());
        }
    }

    pub(super) fn settle_owed_page_focus(&self, window: &Window, cx: &mut Context<Self>) {
        if self.owed_page_focus.0.is_none()
            || self.overlay_covers_page()
            || self.menu_or_prompt_holds_keys()
            || !window.is_window_active()
        {
            return;
        }
        cx.defer_in(window, |view, window, cx| {
            let Some(tab) = view.owed_page_focus.0.take() else {
                return;
            };
            let shown = view.page_focus_target().is_some_and(|page| page.id == tab);
            if shown && view.page_keeps_keys_after_commit(&tab, window, cx) {
                view.focus_engine_page(tab, FocusRestore::None, window, cx);
            } else if shown {
                view.owe_page_focus(&tab);
            }
        });
    }

    pub(super) fn take_commit_refocus_in_flight(&mut self, tab: &TabId) -> bool {
        let Some(index) = self.commit_refocus_in_flight.iter().position(|t| t == tab) else {
            return false;
        };
        self.commit_refocus_in_flight.swap_remove(index);
        true
    }
}
