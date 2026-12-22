use ardia_theme::layout::panel::POPOVER_MARGIN;
use gpui::{AnyElement, IntoElement, ParentElement, Styled, div};

use crate::scale::px;
use crate::window::layout::Rect;

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct PanelColumn {
    pub page: Rect,
    pub drop: f32,
}

impl PanelColumn {
    pub fn whole(page: Rect) -> Self {
        Self { page, drop: 0.0 }
    }

    pub fn over(pane: Rect, page: Rect) -> Self {
        Self {
            page: Rect::new(pane.x, page.y, pane.w, page.h),
            drop: (pane.y - page.y).max(0.0),
        }
    }

    pub fn pane(&self) -> Rect {
        let Rect { x, y, w, h } = self.page;
        Rect::new(x, y + self.drop, w, h - self.drop)
    }

    pub fn drop_from(&self, top: f32) -> f32 {
        if self.drop == 0.0 {
            return 0.0;
        }
        (self.page.y + self.drop + POPOVER_MARGIN - top).max(0.0)
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct PanelPlace {
    pub left: f32,
    pub top: f32,
    pub drop: f32,
    pub bottom: f32,
    pub from_right: bool,
}

impl PanelPlace {
    pub fn hold(self, panel: impl IntoElement) -> AnyElement {
        let place = div().absolute().left(px(self.left)).top(px(self.top));
        if self.drop <= 0.0 {
            return place.child(panel).into_any_element();
        }
        place
            .h(px((self.bottom - self.top).max(0.0)))
            .flex()
            .flex_col()
            .child(div().min_h_0().flex_shrink_1().flex_basis(px(self.drop)))
            .child(div().flex_none().child(panel))
            .into_any_element()
    }
}
