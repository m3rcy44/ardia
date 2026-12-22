use super::*;
use crate::pin_share::holder_of;

impl Tx<'_> {
    pub(super) fn show_after_close(&mut self, window: &WindowId, next: &TabId) {
        let behind = self.s.focus_order.first() != Some(window);
        let seen_elsewhere = holder_of(self.s, next).is_some_and(|page| {
            let holder = self.s.windows.get(&page.window_id);
            holder.is_some_and(|w| crate::tab_use::shown_in(self.s, w).contains(&page.id))
        });
        if behind && seen_elsewhere {
            self.activate_in_place(next);
        } else {
            self.activate(next);
        }
    }
}
