use super::{SettingsWindowView, field_text};
use crate::look::Palette;
use crate::primitives::list::group;
use crate::primitives::tokens::space;
use crate::scale::px;
use crate::settings::data::ADDRESS_FIELDS;
use gpui::{AnyElement, Context, Focusable, ScrollHandle, Window, prelude::*};

pub(super) fn typed(view: &SettingsWindowView, cx: &Context<SettingsWindowView>) -> Vec<String> {
    (0..ADDRESS_FIELDS.len())
        .map(|index| field_text(view, index, cx))
        .collect()
}

pub(super) fn draw(view: &SettingsWindowView, p: &Palette, rows: Vec<AnyElement>) -> AnyElement {
    group(p, rows)
        .id("address-rows")
        .mt(px(space::XXL))
        .flex_initial()
        .min_h_0()
        .overflow_y_scroll()
        .track_scroll(&view.sub.address_rows)
        .into_any_element()
}

pub(super) fn keep_the_focused_one_in_view(
    view: &mut SettingsWindowView,
    window: &mut Window,
    cx: &mut Context<SettingsWindowView>,
) {
    view.sub.address_rows = ScrollHandle::new();
    for (row, field) in view.sub.fields.clone().into_iter().enumerate() {
        let focus = field.focus_handle(cx);
        let watch = cx.on_focus(&focus, window, move |_, window, cx| {
            cx.defer_in(window, move |view, _, cx| {
                view.sub.address_rows.scroll_to_item(row);
                cx.notify();
            });
        });
        view.sub.subscriptions.push(watch);
    }
}
