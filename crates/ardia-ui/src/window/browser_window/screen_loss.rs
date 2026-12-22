use std::sync::Arc;
use std::time::Duration;

use ardia_state::tabs::Tab;
use gpui::{Context, DisplayEvent, DisplayId, Subscription, Task, Window};

use super::BrowserWindowView;
use crate::window::lost_screen::{Glance, LostScreen, Step, WindowSight};

const LOOK_TICK: Duration = Duration::from_millis(250);
const UNSURE_TICK: Duration = Duration::from_secs(2);

#[derive(Default)]
pub(super) struct ScreenLoss {
    screen: LostScreen<DisplayId>,
    task: Option<Task<()>>,
}

pub(super) fn follow_displays(
    window: &Window,
    cx: &mut Context<BrowserWindowView>,
) -> Subscription {
    let handle = window.window_handle();
    let view = cx.weak_entity();
    cx.observe_displays(move |event, cx| {
        let view = view.clone();
        let _ = handle.update(cx, |_, window, cx| {
            let _ = view.update(cx, |view, cx| view.on_display_event(event, window, cx));
        });
    })
}

impl BrowserWindowView {
    pub(super) fn full_screen_page(&self) -> Option<&Arc<Tab>> {
        self.state.fullscreen_tab(self.window_id.as_str())
    }

    fn glance(&self, window: &Window) -> Glance {
        let seen = self.host.window_sight(window);
        Glance {
            sight: seen.sight,
            space_switches: seen.space_switches,
            full: window.is_fullscreen(),
            focused: window.is_window_active(),
            for_page: self.page_full_screen.entered_for_page(),
        }
    }

    pub(super) fn note_full_screen_display(&mut self, window: &Window, cx: &Context<Self>) {
        let glance = if window.is_fullscreen() {
            self.glance(window)
        } else {
            Glance {
                sight: WindowSight::Shown,
                space_switches: 0,
                full: false,
                focused: false,
                for_page: false,
            }
        };
        let display = window.display(cx).map(|display| display.id());
        self.screen_loss.screen.note(display, glance, |id| {
            cx.displays().iter().any(|display| display.id() == id)
        });
    }

    fn on_display_event(
        &mut self,
        event: DisplayEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        match event {
            DisplayEvent::Added(display) => self.screen_loss.screen.added(display),
            DisplayEvent::Removed(display) => {
                let now = cx.background_executor().now();
                let switches = self.host.window_sight(window).space_switches;
                if self.screen_loss.screen.removed(display, switches, now) {
                    log::info!("full screen: the window's screen went away");
                    self.follow_lost_screen(window, cx);
                }
            }
            _ => {}
        }
    }

    fn follow_lost_screen(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.screen_loss.task = Some(cx.spawn_in(window, async move |view, cx| {
            let mut pause = LOOK_TICK;
            loop {
                cx.background_executor().timer(pause).await;
                let next = view.update_in(cx, |view, window, cx| view.step_lost_screen(window, cx));
                match next {
                    Ok(Some(next)) => pause = next,
                    _ => return,
                }
            }
        }));
    }

    fn step_lost_screen(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Option<Duration> {
        let glance = self.glance(window);
        let now = cx.background_executor().now();
        match self.screen_loss.screen.step(glance, now) {
            Step::Wait if glance.sight == WindowSight::Unsure => Some(UNSURE_TICK),
            Step::Wait => Some(LOOK_TICK),
            Step::Leave => {
                log::info!("full screen: leaving it, macOS kept the window out of sight");
                if self.full_screen_page().is_some() {
                    self.host.will_exit_page_full_screen();
                }
                window.toggle_fullscreen();
                Some(LOOK_TICK)
            }
            Step::Enter => {
                log::info!("full screen: going back in on the screen that is left");
                window.toggle_fullscreen();
                None
            }
            Step::Done => None,
        }
    }
}
